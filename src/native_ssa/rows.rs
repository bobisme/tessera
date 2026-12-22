//! Exact private runtime declarations for `buffer<rows>`, the single owner of
//! a table or a sequence with String or Rune fields: its rows, text and index.
use super::{
    Effect, FunctionId, Module, Signature, Type, Verified,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
    text::OWNED_TEXT,
};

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
    Frequencies,
    RuneFrequencies,
    Runes,
    Words,
    Slice,
    Filter,
    Sorted,
    FromInts,
    ToInts,
    IntFrequencies,
    Split,
    Offsets,
    Concat,
    FormatInt,
    FormatBool,
    FormatRune,
    FormatF32,
    FormatReal,
    /// Hold a precision warning until the entry succeeds.
    WarnInexact,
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
    Place,
    Remove,
    Flatten,
    FlattenSpan,
    Group,
    GroupInts,
    Order,
    OrderSpan,
    Pick,
    PickSpan,
    /// Exchange an owned collection with the one in a lane.
    Swap,
    SwapSpan,
}

impl Helper {
    const ALL: [Self; 53] = [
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
        Self::Words,
        Self::Slice,
        Self::Filter,
        Self::Sorted,
        Self::FromInts,
        Self::ToInts,
        Self::IntFrequencies,
        Self::Split,
        Self::Offsets,
        Self::Concat,
        Self::FormatInt,
        Self::FormatBool,
        Self::FormatRune,
        Self::FormatF32,
        Self::FormatReal,
        Self::WarnInexact,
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
        Self::Place,
        Self::Remove,
        Self::Flatten,
        Self::FlattenSpan,
        Self::Group,
        Self::GroupInts,
        Self::Order,
        Self::OrderSpan,
        Self::Pick,
        Self::PickSpan,
        Self::Swap,
        Self::SwapSpan,
    ];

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
                &[LOAN, INT, INT],
                &[(Type::TEXT, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::Word => ("nc_rows_word_v1", &[LOAN, INT, INT], &[NUMBER, FLAG], READ),
            Self::SetText => (
                "nc_rows_set_text_v1",
                &[STAGING, INT, INT, TEXT],
                &[FLAG],
                WRITE,
            ),
            Self::SetWord => (
                "nc_rows_set_word_v1",
                &[STAGING, INT, INT, INT],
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
            Self::Frequencies => ("nc_rows_frequencies_v1", &[LOAN], &[OWNER, FLAG], BUILD),
            Self::RuneFrequencies => (
                "nc_rows_rune_frequencies_v1",
                &[TEXT],
                &[OWNER, FLAG],
                BUILD,
            ),
            Self::Runes => ("nc_rows_runes_v1", &[TEXT], &[OWNER, FLAG], BUILD),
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
            Self::IntFrequencies => ("nc_rows_frequencies_i64_v1", &[SPAN], &[OWNER, FLAG], BUILD),
            Self::Split => ("nc_rows_split_v1", &[TEXT, TEXT], &[OWNER, FLAG], BUILD),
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
            Self::WarnInexact => ("nc_warn_inexact_v1", &[TEXT, INT], &[], BUILD),
            // A schema is a descriptor and the offset of its entry.
            Self::Make => ("nc_rows_make_v1", &[INT, TEXT, INT], &[OWNER, FLAG], BUILD),
            Self::Child => (
                "nc_rows_child_v1",
                &[LOAN, INT, INT],
                &[(Type::ROWS, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::Span => (
                "nc_rows_span_v1",
                &[LOAN, INT, INT],
                &[(super::sequence::BUFFER, ResultMode::View(0)), FLAG],
                READ,
            ),
            Self::F32 => (
                "nc_rows_f32_v1",
                &[LOAN, INT, INT],
                &[(Type::F32, ResultMode::Scalar), FLAG],
                READ,
            ),
            Self::F64 => (
                "nc_rows_f64_v1",
                &[LOAN, INT, INT],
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
                &[STAGING, INT, INT, F32],
                &[FLAG],
                WRITE,
            ),
            Self::SetF64 => (
                "nc_rows_set_f64_v1",
                &[STAGING, INT, INT, REAL],
                &[FLAG],
                WRITE,
            ),
            Self::Extend => ("nc_rows_extend_v1", &[TAKEN, LOAN], &[OWNER, FLAG], WRITE),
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
            Self::Order => ("nc_rows_order_v1", &[LOAN], &[WORDS, FLAG], BUILD),
            Self::OrderSpan => ("nc_rows_order_span_v1", &[SPAN, INT], &[WORDS, FLAG], BUILD),
            Self::Pick => ("nc_rows_pick_v1", &[LOAN, SPAN], &[OWNER, FLAG], BUILD),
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

/// Admit exact signatures from the fixed runtime registry.
pub(crate) fn admitted(module: Verified<'_>) -> Vec<(&'static str, &'static Signature)> {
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
        .collect()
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
        Helper::WarnInexact,
    ]
    .map(|helper| helper.spec().0);
    module.functions.iter().any(|f| {
        f.body.is_none()
            && (texts.contains(&f.name.as_str())
                || f.name == same
                || names.contains(&f.name.as_str()))
    })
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
