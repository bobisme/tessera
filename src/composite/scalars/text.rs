use super::bytes::ByteOp;
use super::collections;
use super::integer::Integer;
use super::json::JsonOp;
use super::random::RandomOp;
use super::runtime::{Binary, Kind, Scalar};
use super::schema::SchemaOp;
use super::sha256::sha256_hex;
use super::tables::{self, TableOp};
use super::value_ops;
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_properties::{
    CodePointSetData,
    props::{Alphabetic, Lowercase, Uppercase, WhiteSpace},
};
use std::borrow::Cow;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TextOp {
    Encode,
    Decode,
    DecodeLossy,
    Sha256Hex,
    ToRunes,
    FromRunes,
    RuneIds,
    Graphemes,
    Lower,
    Upper,
    /// Whether a rune has a property, given by name.
    Is,
    /// The bits set in both of two whole numbers.
    IntAnd,
    /// A function of one or two F64 values, given by name.
    RealCall,
    Words,
    Trim,
    Normalize,
    ScalarOffsets,
    GraphemeOffsets,
    SliceBytes,
    SplitLiteral,
    JoinLiteral,
    /// Every match of a regular expression, or the first few.
    RegexSpans,
    RealFromDecimal,
    Length,
    Index,
    Slice,
    ConcatSeq,
    BadSegmentOffset,
    Stack,
    Filter,
    EqualEach,
    Sort,
    SortBy,
    Reverse,
    Distinct,
    /// Checked `sum` (Add) or `product` (Mul).
    Reduce(Binary),
    IsOk,
    IoTextOk,
    GetOr,
    ErrorOffset,
    ByteStorage(ByteOp),
    Table(TableOp),
    Json(JsonOp),
    Schema(SchemaOp),
    Random(RandomOp),
}

impl TextOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "encodeUtf8" => Self::Encode,
            "decodeUtf8" => Self::Decode,
            "decodeUtf8Lossy" => Self::DecodeLossy,
            "sha256Hex" => Self::Sha256Hex,
            "toRunes" => Self::ToRunes,
            "fromRunes" => Self::FromRunes,
            "runeIds" => Self::RuneIds,
            "graphemes" => Self::Graphemes,
            "unicodeLower" => Self::Lower,
            "unicodeUpper" => Self::Upper,
            "unicodeIs" => Self::Is,
            "intAnd" => Self::IntAnd,
            "f64Call" => Self::RealCall,
            "unicodeWords" => Self::Words,
            "unicodeTrim" => Self::Trim,
            "unicodeNormalize" => Self::Normalize,
            "unicodeScalarOffsets" => Self::ScalarOffsets,
            "unicodeGraphemeOffsets" => Self::GraphemeOffsets,
            "unicodeSliceBytes" => Self::SliceBytes,
            "unicodeSplitLiteral" => Self::SplitLiteral,
            "unicodeJoinLiteral" => Self::JoinLiteral,
            "regexSpans" => Self::RegexSpans,
            "f64FromDecimal" => Self::RealFromDecimal,
            "length" => Self::Length,
            "slice" => Self::Slice,
            "concatSeq" => Self::ConcatSeq,
            "badSegmentOffset" => Self::BadSegmentOffset,
            "stack" => Self::Stack,
            "filter" => Self::Filter,
            "equalEach" => Self::EqualEach,
            "sort" => Self::Sort,
            "sortBy" => Self::SortBy,
            "distinct" => Self::Distinct,
            "isOk" => Self::IsOk,
            "ioTextOk" => Self::IoTextOk,
            "utf8Or" => Self::GetOr,
            "utf8ErrorOffset" => Self::ErrorOffset,
            _ => match TableOp::named(name) {
                Some(op) => Self::Table(op),
                None => match JsonOp::named(name) {
                    Some(op) => Self::Json(op),
                    None => match ByteOp::named(name) {
                        Some(op) => Self::ByteStorage(op),
                        None => match SchemaOp::named(name) {
                            Some(op) => Self::Schema(op),
                            None => Self::Random(RandomOp::named(name)?),
                        },
                    },
                },
            },
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Encode => "encodeUtf8",
            Self::Decode => "decodeUtf8",
            Self::DecodeLossy => "decodeUtf8Lossy",
            Self::Sha256Hex => "sha256Hex",
            Self::ToRunes => "toRunes",
            Self::FromRunes => "fromRunes",
            Self::RuneIds => "runeIds",
            Self::Graphemes => "graphemes",
            Self::Lower => "unicodeLower",
            Self::Upper => "unicodeUpper",
            Self::Is => "unicodeIs",
            Self::IntAnd => "intAnd",
            Self::RealCall => "f64Call",
            Self::Words => "unicodeWords",
            Self::Trim => "unicodeTrim",
            Self::Normalize => "unicodeNormalize",
            Self::ScalarOffsets => "unicodeScalarOffsets",
            Self::GraphemeOffsets => "unicodeGraphemeOffsets",
            Self::SliceBytes => "unicodeSliceBytes",
            Self::SplitLiteral => "unicodeSplitLiteral",
            Self::JoinLiteral => "unicodeJoinLiteral",
            Self::RegexSpans => "regexSpans",
            Self::RealFromDecimal => "f64FromDecimal",
            Self::Length => "length",
            Self::Index => "index",
            Self::Slice => "slice",
            Self::ConcatSeq => "concatSeq",
            Self::BadSegmentOffset => "badSegmentOffset",
            Self::Stack => "stack",
            Self::Filter => "filter",
            Self::EqualEach => "equalEach",
            Self::Sort => "sort",
            Self::SortBy => "sortBy",
            Self::Reverse => "reverse",
            Self::Distinct => "distinct",
            Self::Reduce(Binary::Mul) => "product",
            Self::Reduce(_) => "sum",
            Self::IsOk => "isOk",
            Self::IoTextOk => "ioTextOk",
            Self::GetOr => "utf8Or",
            Self::ErrorOffset => "utf8ErrorOffset",
            Self::ByteStorage(op) => op.name(),
            Self::Table(op) => op.name(),
            Self::Json(op) => op.name(),
            Self::Schema(op) => op.name(),
            Self::Random(op) => op.name(),
        }
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::Slice | Self::SliceBytes | Self::RegexSpans | Self::RealCall => 3,
            Self::ByteStorage(op) => op.arity(),
            Self::Json(op) => op.arity(),
            Self::Schema(op) => op.arity(),
            Self::Table(op) => op.arity(),
            Self::Random(op) => op.arity(),
            Self::Index
            | Self::Normalize
            | Self::SplitLiteral
            | Self::JoinLiteral
            | Self::BadSegmentOffset
            | Self::GetOr
            | Self::Filter
            | Self::EqualEach
            | Self::SortBy
            | Self::Is
            | Self::IntAnd
            | Self::RuneIds => 2,
            _ => 1,
        }
    }

    pub(super) fn bounds(self) -> bool {
        matches!(self, Self::Index | Self::Slice)
    }

    pub(super) fn kind<'a>(
        self,
        value: &Kind,
        mut extras: impl Iterator<Item = &'a Kind>,
        hint: Option<&Kind>,
    ) -> Result<Kind, String> {
        use Kind::*;
        match self {
            Self::Table(op) => return op.kind(value, extras),
            Self::ByteStorage(op) => return op.kind(value, extras),
            Self::Json(op) => return op.kind(value, extras),
            Self::Schema(op) => return op.kind(value, extras),
            Self::Random(op) => return op.kind(value, extras),
            Self::Reduce(_) => {
                return match value {
                    Seq(cell) | Dense(cell, _) if cell.integer() => Ok(Kind::INT),
                    Seq(cell) | Dense(cell, _) if cell.numeric() => Ok(cell.as_ref().clone()),
                    _ => Err(format!(
                        "{} needs a Seq or Vec of numbers, got {value}",
                        self.name()
                    )),
                };
            }
            Self::Reverse => {
                return match value.linear_element() {
                    Some(_) => Ok(value.clone()),
                    None => Err(format!("reverse expects a Seq or Vec, got {value}")),
                };
            }
            Self::EqualEach => {
                return collections::mask_kind(extras.next().expect("checked arity"), value, false);
            }
            Self::Sort | Self::SortBy | Self::Distinct => {
                let item = value
                    .linear_element()
                    .ok_or_else(|| format!("{} expects a Seq or Vec, got {value}", self.name()))?;
                let key = if matches!(self, Self::SortBy) {
                    let keys = extras.next().expect("checked arity");
                    keys.linear_element()
                        .ok_or_else(|| format!("sortBy expects a Seq or Vec of keys, got {keys}"))?
                } else {
                    item
                };
                if matches!(self, Self::Distinct) {
                    key.require_hashable()?;
                    return Ok(value.with_dynamic_length());
                }
                if !key.ordered() {
                    return Err(format!(
                        "{key} is not an ordered key; use explicit comparable sort keys"
                    ));
                }
                return Ok(value.clone());
            }
            _ => {}
        }
        let valid = match self {
            Self::Index | Self::Slice => extras.all(Kind::whole),
            Self::IntAnd => extras.all(|kind| kind == value || kind.integer() && value.integer()),
            Self::SliceBytes | Self::Normalize => extras.all(Kind::integer),
            Self::GetOr | Self::RuneIds | Self::SplitLiteral | Self::JoinLiteral | Self::Is => {
                extras.eq([&String])
            }
            Self::RegexSpans => extras.eq([&Kind::INT, &String]),
            Self::RealCall => extras.eq([&String, &Real]),
            Self::BadSegmentOffset => extras
                .next()
                .is_some_and(super::repetition::integer_offsets),
            Self::Filter => match extras.next() {
                Some(Seq(el)) => **el == Bool,
                Some(Dense(el, shape)) => **el == Bool && shape.len() == 1,
                _ => false,
            },
            _ => true,
        };
        if !valid {
            return Err(match self {
                Self::GetOr => "utf8Or expects a String fallback".into(),
                Self::RuneIds => "runeIds expects a String alphabet".into(),
                Self::SplitLiteral => "unicodeSplitLiteral expects a String separator".into(),
                Self::JoinLiteral => "unicodeJoinLiteral expects a String separator".into(),
                Self::RegexSpans => "a regular expression is a String".into(),
                Self::Normalize => "unicodeNormalize expects an Int form".into(),
                Self::Filter => "filter expects a function that returns a Bool, or a mask with one Bool per item".into(),
                Self::BadSegmentOffset => "badSegmentOffset expects Seq Int offsets".into(),
                Self::Index | Self::Slice => format!(
                    "{} expects Int offsets; divide whole numbers with quotient(a, b), since ÷ returns an F64",
                    self.name()
                ),
                _ => format!("{} expects Int offsets", self.name()),
            });
        }
        Ok(match (self, value) {
            (Self::Encode, String) => Bytes,
            (Self::Decode, Bytes) => Kind::result(String, Utf8Error),
            (Self::DecodeLossy, Bytes) => String,
            (Self::Sha256Hex, Bytes) => String,
            (Self::ToRunes, String) => Kind::seq(Rune),
            (Self::FromRunes, Seq(el)) if **el == Rune => String,
            (Self::JoinLiteral, Seq(el)) if **el == String => String,
            (Self::RuneIds, String) => Kind::result(Kind::seq(Kind::INT), Kind::INT),
            (Self::Graphemes | Self::Words | Self::SplitLiteral, String) => Kind::seq(String),
            (Self::Lower | Self::Upper | Self::Trim | Self::Normalize, String) => String,
            (Self::Is, Rune) => Bool,
            (Self::RealCall, Real) => Real,
            (Self::IntAnd, value) if value.sized() => value.clone(),
            (Self::IntAnd, value) if value.integer() => Kind::INT,
            (Self::ScalarOffsets | Self::GraphemeOffsets, String) => Kind::seq(Kind::INT),
            (Self::SliceBytes, String) => Option(String.into()),
            (Self::RegexSpans, String) => Kind::seq(Kind::seq(Option(
                Tuple([Kind::INT, Kind::INT].into()).into(),
            ))),
            (Self::RealFromDecimal, String) => Option(Real.into()),
            (Self::Length, String | Bytes | Seq(_) | Dense(..) | Map(..) | Set(_)) => Kind::INT,
            (Self::Index, String) => Rune,
            (Self::Index, Bytes) => Kind::U8,
            (Self::Index, Seq(_) | Dense(..)) => value.element().expect("collection element"),
            (Self::Slice, String | Bytes | Seq(_)) => value.clone(),
            (Self::ConcatSeq, Seq(part)) if matches!(part.as_ref(), Seq(_) | Bytes) => {
                part.as_ref().clone()
            }
            (Self::BadSegmentOffset, Seq(_)) => Kind::Option(Kind::INT.into()),
            (Self::Stack, _) => return value.stack_kind(hint),
            (Self::Filter, Seq(_)) => value.clone(),
            (Self::Filter, Dense(el, shape)) if shape.len() == 1 => {
                Dense(el.clone(), [None].into())
            }
            (Self::IsOk, Result(..)) => Bool,
            (Self::IoTextOk, String) => Kind::result(String, IoError),
            (Self::GetOr, Result(ok, err)) if **ok == String && **err == Utf8Error => String,
            (Self::ErrorOffset, Result(ok, err)) if **ok == String && **err == Utf8Error => {
                Kind::INT
            }
            _ => return Err(format!("{} does not accept {value}", self.name())),
        })
    }

    pub(super) fn apply(
        self,
        value: &Scalar,
        mut extra: impl Iterator<Item = Scalar>,
        kind: &Kind,
    ) -> Result<Scalar, String> {
        use Scalar::*;
        Ok(match (self, value) {
            (Self::Random(op), value) => return op.apply(value, extra),
            (Self::ByteStorage(op), value) => op.apply(value, extra),
            (Self::Json(op), value) => op.apply(value, extra),
            (Self::Schema(op), value) => op.apply(value, extra),
            (Self::Encode, String(s)) => Bytes(s.bytes()),
            (Self::Decode, Bytes(b)) => value_ops::decode_utf8(b),
            (Self::DecodeLossy, Bytes(b)) => {
                String(std::string::String::from_utf8_lossy(b).as_ref().into())
            }
            (Self::Sha256Hex, Bytes(b)) => String(sha256_hex(b).into()),
            (Self::ToRunes, String(s)) => Seq(s.chars().map(Rune).collect()),
            (Self::FromRunes, Seq(rs)) => value_ops::from_runes(rs),
            (Self::RuneIds, String(text)) => {
                let Some(String(alphabet)) = extra.next() else {
                    unreachable!("checked String alphabet");
                };
                value_ops::rune_ids(text, &alphabet)
            }
            (Self::Graphemes, String(s)) => {
                Seq(s.graphemes(true).map(|s| String(s.into())).collect())
            }
            (Self::Lower, String(s)) => {
                let lower = CaseMapper::new().lowercase_to_string(s, &LanguageIdentifier::UNKNOWN);
                String(match lower {
                    Cow::Borrowed(_) => s.clone(),
                    Cow::Owned(lower) => lower.into(),
                })
            }
            (Self::Upper, String(s)) => {
                let upper = CaseMapper::new().uppercase_to_string(s, &LanguageIdentifier::UNKNOWN);
                String(match upper {
                    Cow::Borrowed(_) => s.clone(),
                    Cow::Owned(upper) => upper.into(),
                })
            }
            (Self::Is, Rune(rune)) => {
                let Some(String(property)) = extra.next() else {
                    unreachable!("checked property name");
                };
                Bool(match &*property {
                    "letter" => CodePointSetData::new::<Alphabetic>().contains(*rune),
                    "upper" => CodePointSetData::new::<Uppercase>().contains(*rune),
                    "lower" => CodePointSetData::new::<Lowercase>().contains(*rune),
                    "space" => CodePointSetData::new::<WhiteSpace>().contains(*rune),
                    _ => return Err("unknown Unicode property".into()),
                })
            }
            (Self::RealCall, &Real(second)) => {
                let (Some(String(name)), Some(Real(first))) = (extra.next(), extra.next()) else {
                    unreachable!("checked operands");
                };
                Real(real_call(&name, first, second)?)
            }
            (Self::IntAnd, Int(b)) => {
                let Some(Int(a)) = extra.next() else {
                    unreachable!("checked whole numbers");
                };
                Int(a.and(&b))
            }
            (Self::Words, String(_)) => {
                let whitespace = CodePointSetData::new::<WhiteSpace>();
                value.words(|ch| whitespace.contains(ch))
            }
            (Self::Trim, String(s)) => {
                let whitespace = CodePointSetData::new::<WhiteSpace>();
                String(s.trim_matches(|ch: char| whitespace.contains(ch)).into())
            }
            (Self::Normalize, String(s)) => {
                let Some(Int(form)) = extra.next() else {
                    unreachable!("checked normalization form type");
                };
                let normalized: std::string::String = match form.word_or_error()? {
                    0 => s.nfc().collect(),
                    1 => s.nfd().collect(),
                    2 => s.nfkc().collect(),
                    3 => s.nfkd().collect(),
                    _ => return Err("unknown Unicode normalization form".into()),
                };
                String(normalized.into())
            }
            (Self::ScalarOffsets, String(s)) => {
                value_ops::byte_offsets(s.char_indices().map(|(at, _)| at), s.len())
            }
            (Self::GraphemeOffsets, String(s)) => {
                value_ops::byte_offsets(s.grapheme_indices(true).map(|(at, _)| at), s.len())
            }
            (Self::SliceBytes, String(s)) => value_ops::slice_bytes(
                s,
                &extra.next().expect("checked start"),
                &extra.next().expect("checked end"),
            ),
            (Self::SplitLiteral, String(s)) => {
                let Some(String(separator)) = extra.next() else {
                    unreachable!("checked String separator");
                };
                value_ops::split_literal(s, &separator)
            }
            (Self::JoinLiteral, Seq(pieces)) => {
                let Some(String(separator)) = extra.next() else {
                    unreachable!("checked String separator");
                };
                value_ops::join_literal(pieces, &separator)
            }
            (Self::RegexSpans, String(s)) => {
                let (Some(Int(limit)), Some(String(pattern))) = (extra.next(), extra.next()) else {
                    unreachable!("checked regular expression");
                };
                regex_spans(&pattern, s, &limit)?
            }
            (Self::RealFromDecimal, String(s)) => value_ops::real_from_decimal(s),
            (Self::Reduce(op), _) => value_ops::reduce(op, value, kind)?,
            (Self::Length, _) => value.length(),
            (Self::Table(TableOp::SerializeSorted), _) => {
                String(tables::sorted_json(value).to_string().into())
            }
            (Self::Table(op), _) => op.apply(value, extra, kind)?,
            (Self::Stack, _) => collections::stack(value, kind)?,
            (Self::Filter, _) => {
                collections::filter(&extra.next().expect("checked filter mask"), value)?
            }
            (Self::EqualEach, _) => collections::mask(
                &extra.next().expect("checked operand"),
                value,
                PartialEq::eq,
            )?,
            (Self::Sort, _) => collections::sort(value, value)?,
            (Self::SortBy, _) => collections::sort(value, &extra.next().expect("checked keys"))?,
            (Self::Reverse, _) => value_ops::reverse(value),
            (Self::Distinct, _) => collections::distinct(value)?,
            (Self::BadSegmentOffset, Seq(items)) => {
                let Seq(offsets) = extra.next().expect("checked operand") else {
                    unreachable!("checked offset type");
                };
                Scalar::Option(
                    value_ops::invalid_segment_offset(&offsets, items.len())
                        .map(|index| Scalar::int(index as i64).into()),
                )
            }
            (Self::ConcatSeq, Seq(parts)) if *kind == Kind::Bytes => {
                value_ops::concat_bytes(parts)?
            }
            // The plan knows which sequences may grow in place.
            (Self::ConcatSeq, Seq(parts)) => value_ops::concat_seq(parts, None),
            (Self::Index, _) => value_ops::index(value, &extra.next().expect("checked offset"))?,
            (Self::Slice, _) => value_ops::slice(
                value,
                &extra.next().expect("checked start"),
                &extra.next().expect("checked end"),
            )?,
            (Self::IsOk, Result(result)) => Bool(result.is_ok()),
            (Self::IoTextOk, String(text)) => Scalar::ok(String(text.clone())),
            (Self::GetOr, Result(result)) => {
                let Some(String(fallback)) = extra.next() else {
                    unreachable!("checked String fallback");
                };
                result.as_deref().cloned().unwrap_or(String(fallback))
            }
            (Self::ErrorOffset, _) => value_ops::utf8_error_offset(value)?,
            _ => unreachable!("checked text operation"),
        })
    }
}

/// Whether a JSON number is whole and needs more than 64 bits. The reader keeps
/// only the nearest F64 of most of them, so they must not become an Int.
fn beyond_word(value: &serde_json::Value) -> bool {
    value.as_i64().is_none()
        && (value.as_f64())
            .is_some_and(|x| x.fract() == 0.0 && x.abs() >= 9_223_372_036_854_775_808.0)
}

pub(super) fn input(kind: &Kind, value: &serde_json::Value) -> Result<Scalar, String> {
    if matches!(kind, Kind::Int(None) | Kind::I64) && beyond_word(value) {
        return Err("expected a whole number of at most 64 bits".into());
    }
    // A type error may involve arbitrary user text or an entire byte buffer.
    // The caller supplies the argument position; keep the payload out of errors.
    let expected = || format!("expected {kind}");
    let rune = |v: &serde_json::Value| {
        let mut chars = v.as_str()?.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) => Some(ch),
            _ => None,
        }
    };
    let scalar = match kind {
        // Parsed JSON integers already have the exact representation used by
        // Int. Avoid formatting and reparsing each position in a sequence.
        // Other numeric representations keep the launcher's existing rules.
        Kind::Int(range) if value.is_i64() => value
            .as_i64()
            .filter(|n| range.is_none_or(|(lo, hi)| (lo..=hi).contains(n)))
            .map(Scalar::int),
        Kind::I64 if value.is_i64() => value.as_i64().map(Scalar::int),
        Kind::U8 if value.is_i64() => value
            .as_i64()
            .filter(|n| (0..=255).contains(n))
            .map(Scalar::int),
        Kind::String => value.as_str().map(|s| Scalar::String(s.into())),
        Kind::Rune => rune(value).map(Scalar::Rune),
        Kind::Bytes => value.as_array().and_then(|items| {
            items
                .iter()
                .map(|byte| u8::try_from(byte.as_u64()?).ok())
                .collect::<Option<_>>()
                .map(Scalar::Bytes)
        }),
        Kind::Seq(el) => {
            let items = value.as_array().ok_or_else(expected)?;
            return items
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    input(el, item).map_err(|error| format!("element {}: {error}", i + 1))
                })
                .collect::<Result<_, _>>()
                .map(Scalar::Seq);
        }
        Kind::Dense(el, shape) => return collections::dense_input(el, shape, value),
        Kind::Map(key, item) => return tables::map_input(key, item, value),
        Kind::Set(key) => return tables::set_input(key, value),
        Kind::Tuple(kinds) => {
            let items = value
                .as_array()
                .filter(|items| items.len() == kinds.len())
                .ok_or_else(expected)?;
            return items
                .iter()
                .zip(kinds.iter())
                .enumerate()
                .map(|(i, (item, kind))| {
                    input(kind, item).map_err(|error| format!("member {}: {error}", i + 1))
                })
                .collect::<Result<_, _>>()
                .map(Scalar::Tuple);
        }
        Kind::Record(kinds) => {
            let fields = value
                .as_object()
                .filter(|fields| fields.len() == kinds.len())
                .ok_or_else(expected)?;
            return kinds
                .iter()
                .map(|(name, kind)| {
                    let field = fields.get(name).ok_or_else(expected)?;
                    input(kind, field)
                        .map(|value| (name.as_str().into(), value))
                        .map_err(|error| format!("field {name}: {error}"))
                })
                .collect::<Result<_, _>>()
                .map(Scalar::Record);
        }
        Kind::Option(el) => {
            if value.is_null() {
                return Ok(Scalar::Option(None));
            }
            let (_, payload) = tagged(value)
                .filter(|(tag, _)| *tag == "some")
                .ok_or_else(expected)?;
            return input(el, payload).map(|value| Scalar::Option(Some(value.into())));
        }
        Kind::Result(ok, err) => {
            let (tag, payload) = tagged(value).ok_or_else(expected)?;
            return match tag {
                "ok" => input(ok, payload).map(Scalar::ok),
                "err" => input(err, payload).map(|value| Scalar::Result(Err(value.into()))),
                _ => Err(expected()),
            };
        }
        Kind::Utf8Error | Kind::IoError | Kind::RandomSeedError | Kind::EntropyError => {
            return Err(format!(
                "{kind} must be constructed inside a Tessera program"
            ));
        }
        Kind::RandomKey => serde_json::from_value::<crate::random::Key>(value.clone())
            .ok()
            .map(Into::into)
            .map(Scalar::RandomKey),
        Kind::Nominal(_)
        | Kind::Applied(..)
        | Kind::ErrorSet(_)
        | Kind::SigningKey
        | Kind::Transition(..) => {
            return Err(format!(
                "{kind} must be constructed inside a Tessera program"
            ));
        }
        Kind::Duration => value
            .as_i64()
            .map(|n| Scalar::Duration(crate::modules::Duration::from_nanos(n))),
        Kind::Timestamp => value
            .as_i64()
            .map(|n| Scalar::Timestamp(crate::modules::Timestamp::from_unix_nanos(n))),
        Kind::Instant => return Err("instants cannot be supplied as external arguments".into()),
        Kind::NetHandle => {
            return Err("network handles cannot be supplied as external arguments".into());
        }
        Kind::Path | Kind::NativeString => {
            return Err("native values cannot be supplied as external arguments".into());
        }
        Kind::Unit if value.is_null() => Some(Scalar::Unit),
        Kind::Unit => None,
        kind if value.is_number() || value.is_boolean() => {
            return super::runtime::input(kind.clone(), &value.to_string()).map_err(|_| expected());
        }
        _ => None,
    };
    scalar.ok_or_else(expected)
}

fn tagged(value: &serde_json::Value) -> Option<(&str, &serde_json::Value)> {
    let fields = value.as_object().filter(|fields| fields.len() == 1)?;
    fields
        .iter()
        .next()
        .map(|(tag, value)| (tag.as_str(), value))
}

/// An F64 is always finite, so a result that is not is a failure.
fn real_call(name: &str, first: f64, second: f64) -> Result<f64, String> {
    let (value, shown) = match name {
        "power" => (first.powf(second), format!("power({first}, {second})")),
        "remainder" => (
            first % second,
            format!("the remainder of {first} and {second}"),
        ),
        "atan2" => (first.atan2(second), format!("atan2({first}, {second})")),
        _ => {
            let value = match name {
                "exp" => second.exp(),
                "ln" => second.ln(),
                "log2" => second.log2(),
                "log10" => second.log10(),
                "sin" => second.sin(),
                "cos" => second.cos(),
                "tan" => second.tan(),
                "asin" => second.asin(),
                "acos" => second.acos(),
                "atan" => second.atan(),
                "tanh" => second.tanh(),
                _ => return Err("unknown function of an F64".into()),
            };
            (value, format!("{name}({second})"))
        }
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("{shown} is not a finite number"))
    }
}

/// The byte spans of each match and of its groups. A limit of 0 finds all.
fn regex_spans(pattern: &str, text: &str, limit: &Integer) -> Result<Scalar, String> {
    // A number that does not fit is above any count, so it finds all as well.
    let limit = match limit.word_or_error().map(usize::try_from) {
        Ok(Ok(limit)) => limit,
        _ => 0,
    };
    let mut rows = vec![];
    super::regex::search(pattern, text, limit, |spans| {
        let spans = spans.map(|span| {
            Scalar::Option(span.map(|ends| {
                let ends = ends.map(|at| Scalar::int(at as i64));
                Scalar::Tuple(ends.into()).into()
            }))
        });
        rows.push(Scalar::Seq(spans.collect()));
    })?;
    Ok(Scalar::Seq(rows.into()))
}
