//! Exact private runtime declarations for `buffer<byte>`, one owner of raw
//! bytes. It has the storage of `buffer<utf8>` without its encoding, so each
//! may view the other: text as its bytes, and valid bytes as text.
use super::{
    Effect, FunctionId, Module, Signature, Type, Verified,
    storage::{Contract, Contracts, Owner, Param, ResultMode},
};

pub(crate) const OWNED: ResultMode = ResultMode::Allocate {
    owner: Owner::Unique,
    length: None,
};

/// Whether one type is text and the other its bytes.
pub(crate) fn same_storage(a: &Type, b: &Type) -> bool {
    matches!(
        (*a, *b),
        (Type::TEXT, Type::BYTES) | (Type::BYTES, Type::TEXT)
    )
}

/// The helper that both backends replace, because text has the storage of its
/// bytes.
pub(crate) const ENCODE: &str = "nc_bytes_encode_v1";

/// The helper that reads one byte. Both backends do so without a call.
pub(crate) const GET: &str = "nc_bytes_get_v1";

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Copy,
    Release,
    Same,
    /// The UTF-8 bytes of a text.
    Encode,
    /// A Result tag, the text, and the offset of the first invalid byte.
    Decode,
    /// As `Decode`, for a chunk after an unfinished character. The text and
    /// the new unfinished character are owners.
    DecodeChunk,
    Get,
    Slice,
    /// The scalar value of one character.
    Rune,
    /// Take an owner and append a part.
    Extend,
    /// The offset and the next character of JSON after white space.
    JsonLook,
    /// The offset after a JSON token, a code and the owner of its text.
    JsonToken,
    /// The owner of a quoted JSON string, and its size.
    JsonQuote,
    /// The owner of a text with malformed parts replaced.
    DecodeLossy,
    /// An Option tag and the offset of a needle in a range, from its start.
    Find,
    /// The owner of the digest as hexadecimal digits.
    Sha256,
    /// The owner of the text of a timestamp, and why there is none.
    TimestampText,
    /// The owner of a random key with one more label.
    DeriveInt,
    DeriveText,
    /// An Int that a random key draws, and why there is none.
    RandomInt,
    /// The owner of the key of a seed or of a saved key, and why there is none.
    RandomKey,
    RestoreKey,
    /// The owner of the JSON of a key.
    SaveKey,
    /// The rows of the first children of a key, and why there are none.
    SplitKey,
    /// An F64 that a random key draws, and whether the index was negative.
    RandomUnit,
    /// Whether a character has a Unicode property.
    IsLetter,
    IsUpper,
    IsLower,
    IsSpace,
}

impl Helper {
    const ALL: [Self; 29] = [
        Self::Copy,
        Self::Release,
        Self::Same,
        Self::Encode,
        Self::Decode,
        Self::DecodeChunk,
        Self::Get,
        Self::Slice,
        Self::Rune,
        Self::Extend,
        Self::JsonLook,
        Self::JsonToken,
        Self::JsonQuote,
        Self::DecodeLossy,
        Self::Find,
        Self::Sha256,
        Self::TimestampText,
        Self::DeriveInt,
        Self::DeriveText,
        Self::RandomInt,
        Self::RandomKey,
        Self::RestoreKey,
        Self::SaveKey,
        Self::SplitKey,
        Self::RandomUnit,
        Self::IsLetter,
        Self::IsUpper,
        Self::IsLower,
        Self::IsSpace,
    ];

    fn spec(self) -> (&'static str, Signature, Contract) {
        const LOAN: (Type, Param) = (Type::BYTES, Param::Read);
        const TEXT: (Type, Param) = (Type::TEXT, Param::Read);
        const TAKEN: Param = Param::Take(Owner::Unique);
        const INT: (Type, Param) = (Type::I64, Param::Scalar);
        const FLAG: (Type, ResultMode) = (Type::BOOL, ResultMode::Scalar);
        const BOOL: (Type, Param) = (Type::BOOL, Param::Scalar);
        const MADE: (Type, ResultMode) = (Type::TEXT, super::text::OWNED_TEXT);
        const WORD: (Type, ResultMode) = (Type::I64, ResultMode::Scalar);
        const VIEW: (Type, ResultMode) = (Type::BYTES, ResultMode::View(0));
        let (name, params, results, effects): (_, &[_], &[_], &[_]) = match self {
            Self::Copy => (
                "nc_bytes_copy_v1",
                &[LOAN],
                &[(Type::BYTES, OWNED), FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Release => (
                "nc_bytes_release_v1",
                &[(Type::BYTES, Param::Release(Owner::Unique))],
                &[],
                &[Effect::Host],
            ),
            Self::Same => (
                "nc_bytes_same_v1",
                &[LOAN, LOAN],
                &[FLAG],
                &[Effect::ReadMemory],
            ),
            Self::Encode => (ENCODE, &[TEXT], &[VIEW], &[]),
            Self::Decode => (
                "nc_bytes_decode_v1",
                &[LOAN],
                &[WORD, (Type::TEXT, ResultMode::View(0)), WORD],
                &[Effect::ReadMemory],
            ),
            Self::DecodeChunk => (
                "nc_bytes_decode_chunk_v1",
                &[LOAN, LOAN],
                &[
                    WORD,
                    (Type::TEXT, super::text::OWNED_TEXT),
                    (Type::BYTES, OWNED),
                    WORD,
                    FLAG,
                ],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Get => (GET, &[LOAN, INT], &[WORD, FLAG], &[Effect::ReadMemory]),
            Self::Slice => (
                "nc_bytes_slice_v1",
                &[LOAN, INT, INT],
                &[VIEW, FLAG],
                &[Effect::ReadMemory],
            ),
            Self::Rune => (
                "nc_bytes_rune_v1",
                &[TEXT, INT],
                &[WORD, FLAG],
                &[Effect::ReadMemory],
            ),
            Self::Extend => (
                "nc_bytes_extend_v1",
                &[(Type::BYTES, TAKEN), LOAN],
                &[(Type::BYTES, OWNED), FLAG],
                &[Effect::ReadMemory, Effect::WriteMemory, Effect::Host],
            ),
            // The offset, the byte and token limits, and whether more follows.
            Self::JsonLook => (
                "nc_json_look_v1",
                &[LOAN, INT, INT, INT, BOOL],
                &[WORD, WORD],
                &[Effect::ReadMemory],
            ),
            Self::JsonToken => (
                "nc_json_token_v1",
                &[LOAN, INT, INT, INT, BOOL],
                &[WORD, WORD, MADE, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::JsonQuote => (
                "nc_json_quote_v1",
                &[TEXT, INT],
                &[MADE, WORD],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::DecodeLossy => (
                "nc_bytes_decode_lossy_v1",
                &[LOAN],
                &[MADE, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::Find => (
                "nc_bytes_find_v1",
                &[LOAN, INT, INT, LOAN],
                &[WORD, WORD],
                &[Effect::ReadMemory],
            ),
            Self::Sha256 => (
                "nc_bytes_sha256_v1",
                &[LOAN],
                &[MADE, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            // The time, its zone and the rules.
            Self::TimestampText => (
                "nc_timestamp_text_v1",
                &[INT, TEXT, TEXT],
                &[MADE, WORD],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::DeriveInt => (
                "nc_random_derive_int_v1",
                &[LOAN, INT],
                &[(Type::BYTES, OWNED), FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::DeriveText => (
                "nc_random_derive_text_v1",
                &[LOAN, TEXT],
                &[(Type::BYTES, OWNED), FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            // The index and the bounds.
            Self::RandomInt => (
                "nc_random_int_v1",
                &[LOAN, INT, INT, INT],
                &[WORD, WORD],
                &[Effect::ReadMemory],
            ),
            Self::RandomKey => (
                "nc_random_key_v1",
                &[INT],
                &[(Type::BYTES, OWNED), WORD],
                &[Effect::Host],
            ),
            Self::RestoreKey => (
                "nc_random_restore_v1",
                &[TEXT],
                &[(Type::BYTES, OWNED), WORD],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::SaveKey => (
                "nc_random_save_v1",
                &[LOAN],
                &[MADE, FLAG],
                &[Effect::ReadMemory, Effect::Host],
            ),
            // The count, and the schema of the rows.
            Self::SplitKey => (
                "nc_random_split_v1",
                &[LOAN, INT, TEXT, INT],
                &[(Type::ROWS, super::rows::OWNED), WORD],
                &[Effect::ReadMemory, Effect::Host],
            ),
            Self::RandomUnit => (
                "nc_random_unit_v1",
                &[LOAN, INT],
                &[(Type::F64, ResultMode::Scalar), WORD],
                &[Effect::ReadMemory],
            ),
            Self::IsLetter => ("nc_unicode_is_letter_v1", &[INT], &[FLAG], &[]),
            Self::IsUpper => ("nc_unicode_is_upper_v1", &[INT], &[FLAG], &[]),
            Self::IsLower => ("nc_unicode_is_lower_v1", &[INT], &[FLAG], &[]),
            Self::IsSpace => ("nc_unicode_is_space_v1", &[INT], &[FLAG], &[]),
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

/// Whether a program appends to an owner of bytes.
pub(crate) fn uses_builder(module: Verified<'_>) -> bool {
    uses(module, &[Helper::Extend])
}

/// Whether a program reads or quotes JSON tokens.
pub(crate) fn uses_tokens(module: Verified<'_>) -> bool {
    use Helper::*;
    uses(module, &[JsonLook, JsonToken, JsonQuote])
}

pub(crate) fn uses_lossy(module: Verified<'_>) -> bool {
    uses(module, &[Helper::DecodeLossy])
}

pub(crate) fn uses_find(module: Verified<'_>) -> bool {
    uses(module, &[Helper::Find])
}

pub(crate) fn uses_sha256(module: Verified<'_>) -> bool {
    uses(module, &[Helper::Sha256])
}

pub(crate) fn uses_timestamp_text(module: Verified<'_>) -> bool {
    uses(module, &[Helper::TimestampText])
}

pub(crate) fn uses_random(module: Verified<'_>) -> bool {
    use Helper::*;
    uses(module, &[DeriveInt, DeriveText, RandomInt])
}

/// Whether a program calls a helper on random keys that came after the first.
pub(crate) fn uses_random_operations(module: Verified<'_>) -> bool {
    use Helper::*;
    let later = [RandomKey, RestoreKey, SaveKey, SplitKey, RandomUnit];
    uses(module, &later)
}

fn uses(module: Verified<'_>, helpers: &[Helper]) -> bool {
    helpers.iter().any(|helper| {
        let (name, ..) = helper.spec();
        module
            .functions
            .iter()
            .any(|f| f.body.is_none() && f.name == name)
    })
}

/// Whether the module calls a helper that a launcher without `flat-bytes`
/// lacks. A launcher with effects already had the first three.
pub(crate) fn uses_extended(module: Verified<'_>, provider: bool) -> bool {
    uses(module, &Helper::ALL[if provider { 3 } else { 0 }..])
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
