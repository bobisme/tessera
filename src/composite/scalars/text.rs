use super::bytes::ByteOp;
use super::collections;
use super::json::JsonOp;
use super::random::RandomOp;
use super::runtime::{Kind, Scalar};
use super::tables::{self, TableOp};
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_properties::{CodePointSetData, props::WhiteSpace};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::HashMap, sync::Arc};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug)]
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
    Words,
    Trim,
    Normalize,
    ScalarOffsets,
    GraphemeOffsets,
    SliceBytes,
    SplitLiteral,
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
    Distinct,
    IsOk,
    IoTextOk,
    GetOr,
    ErrorOffset,
    ByteStorage(ByteOp),
    Table(TableOp),
    Json(JsonOp),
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
            "unicodeWords" => Self::Words,
            "unicodeTrim" => Self::Trim,
            "unicodeNormalize" => Self::Normalize,
            "unicodeScalarOffsets" => Self::ScalarOffsets,
            "unicodeGraphemeOffsets" => Self::GraphemeOffsets,
            "unicodeSliceBytes" => Self::SliceBytes,
            "unicodeSplitLiteral" => Self::SplitLiteral,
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
                        None => Self::Random(RandomOp::named(name)?),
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
            Self::Words => "unicodeWords",
            Self::Trim => "unicodeTrim",
            Self::Normalize => "unicodeNormalize",
            Self::ScalarOffsets => "unicodeScalarOffsets",
            Self::GraphemeOffsets => "unicodeGraphemeOffsets",
            Self::SliceBytes => "unicodeSliceBytes",
            Self::SplitLiteral => "unicodeSplitLiteral",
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
            Self::Distinct => "distinct",
            Self::IsOk => "isOk",
            Self::IoTextOk => "ioTextOk",
            Self::GetOr => "utf8Or",
            Self::ErrorOffset => "utf8ErrorOffset",
            Self::ByteStorage(op) => op.name(),
            Self::Table(op) => op.name(),
            Self::Json(op) => op.name(),
            Self::Random(op) => op.name(),
        }
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::Slice | Self::SliceBytes => 3,
            Self::ByteStorage(op) => op.arity(),
            Self::Json(op) => op.arity(),
            Self::Table(op) => op.arity(),
            Self::Random(op) => op.arity(),
            Self::Index
            | Self::Normalize
            | Self::SplitLiteral
            | Self::BadSegmentOffset
            | Self::GetOr
            | Self::Filter
            | Self::EqualEach
            | Self::SortBy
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
            Self::Random(op) => return op.kind(value, extras),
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
            Self::Index | Self::Slice | Self::SliceBytes | Self::Normalize => {
                extras.all(Kind::integer)
            }
            Self::GetOr | Self::RuneIds | Self::SplitLiteral => extras.eq([&String]),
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
                Self::Normalize => "unicodeNormalize expects an Int form".into(),
                Self::Filter => "filter expects a Seq Bool or Vec Bool mask".into(),
                Self::BadSegmentOffset => "badSegmentOffset expects Seq Int offsets".into(),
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
            (Self::RuneIds, String) => Kind::result(Kind::seq(Kind::INT), Kind::INT),
            (Self::Graphemes | Self::Words | Self::SplitLiteral, String) => Kind::seq(String),
            (Self::Lower | Self::Trim | Self::Normalize, String) => String,
            (Self::ScalarOffsets | Self::GraphemeOffsets, String) => Kind::seq(Kind::INT),
            (Self::SliceBytes, String) => Option(String.into()),
            (Self::Length, String | Bytes | Seq(_) | Dense(..) | Map(..) | Set(_)) => Kind::INT,
            (Self::Index, String) => Rune,
            (Self::Index, Bytes) => Kind::BYTE,
            (Self::Index, Seq(_) | Dense(..)) => value.element().expect("collection element"),
            (Self::Slice, String | Bytes | Seq(_)) => value.clone(),
            (Self::ConcatSeq, Seq(part)) if matches!(part.as_ref(), Seq(_)) => {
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
        let mut offset = || {
            let Some(Int(i)) = extra.next() else {
                unreachable!("checked Int offset");
            };
            usize::try_from(i).map_err(|_| format!("offset {i} is out of bounds"))
        };
        Ok(match (self, value) {
            (Self::Random(op), value) => return op.apply(value, extra),
            (Self::ByteStorage(op), value) => op.apply(value, extra),
            (Self::Json(op), value) => op.apply(value, extra),
            (Self::Encode, String(s)) => Bytes(s.as_bytes().into()),
            (Self::Decode, Bytes(b)) => Result(
                std::str::from_utf8(b)
                    .map(|text| String(text.into()).into())
                    .map_err(|error| Utf8Error(error.valid_up_to()).into()),
            ),
            (Self::DecodeLossy, Bytes(b)) => {
                String(std::string::String::from_utf8_lossy(b).as_ref().into())
            }
            (Self::Sha256Hex, Bytes(b)) => String(format!("{:x}", Sha256::digest(b)).into()),
            (Self::ToRunes, String(s)) => Seq(s.chars().map(Rune).collect()),
            (Self::FromRunes, Seq(rs)) => {
                let runes = rs.iter().map(|value| match value {
                    Rune(ch) => *ch,
                    _ => unreachable!("checked rune sequence"),
                });
                String(runes.collect::<std::string::String>().into())
            }
            (Self::RuneIds, String(text)) => {
                let Some(String(alphabet)) = extra.next() else {
                    unreachable!("checked String alphabet");
                };
                let mut ids = HashMap::new();
                for (index, rune) in alphabet.chars().enumerate() {
                    ids.entry(rune).or_insert(index as i64);
                }
                let tokens = text
                    .chars()
                    .enumerate()
                    .map(|(offset, rune)| {
                        ids.get(&rune).copied().map(Int).ok_or(Int(offset as i64))
                    })
                    .collect::<std::result::Result<_, _>>();
                Result(tokens.map(|items| Seq(items).into()).map_err(Into::into))
            }
            (Self::Graphemes, String(s)) => {
                Seq(s.graphemes(true).map(|s| String(s.into())).collect())
            }
            (Self::Lower, String(s)) => {
                let lower = CaseMapper::new().lowercase_to_string(s, &LanguageIdentifier::UNKNOWN);
                String(match lower {
                    Cow::Borrowed(_) => Arc::clone(s),
                    Cow::Owned(lower) => lower.into(),
                })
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
                let normalized: std::string::String = match form {
                    0 => s.nfc().collect(),
                    1 => s.nfd().collect(),
                    2 => s.nfkc().collect(),
                    3 => s.nfkd().collect(),
                    _ => return Err("unknown Unicode normalization form".into()),
                };
                String(normalized.into())
            }
            (Self::ScalarOffsets, String(s)) => {
                Seq(byte_offsets(s.char_indices().map(|(at, _)| at), s.len()))
            }
            (Self::GraphemeOffsets, String(s)) => Seq(byte_offsets(
                s.grapheme_indices(true).map(|(at, _)| at),
                s.len(),
            )),
            (Self::SliceBytes, String(s)) => {
                let part = offset()
                    .ok()
                    .zip(offset().ok())
                    .and_then(|(start, end)| s.get(start..end));
                Option(part.map(|s| String(s.into()).into()))
            }
            (Self::SplitLiteral, String(s)) => {
                let Some(String(separator)) = extra.next() else {
                    unreachable!("checked String separator");
                };
                Seq(s
                    .split(separator.as_ref())
                    .map(|s| String(s.into()))
                    .collect())
            }
            (Self::Length, _) => value.length(),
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
            (Self::Distinct, _) => collections::distinct(value)?,
            (Self::ConcatSeq, Seq(parts)) => Seq(parts
                .iter()
                .flat_map(|part| {
                    let Seq(items) = part else {
                        unreachable!("checked nested sequence");
                    };
                    items.iter().cloned()
                })
                .collect()),
            (Self::BadSegmentOffset, Seq(items)) => {
                let Seq(offsets) = extra.next().expect("checked operand") else {
                    unreachable!("checked offset type");
                };
                Scalar::Option(
                    super::repetition::invalid_offset(&offsets, items.len())
                        .map(|index| Int(index as i64).into()),
                )
            }
            (Self::Index, _) => {
                let index = offset()?;
                match value {
                    String(s) => s.chars().nth(index).map(Rune),
                    Bytes(b) => b.get(index).map(|&byte| Int(i64::from(byte))),
                    Seq(_) | Dense { .. } => collections::major_item(value, index),
                    _ => unreachable!("checked index operand"),
                }
                .ok_or_else(|| format!("index {index} is out of bounds"))?
            }
            (Self::Slice, _) => {
                let start = offset()?;
                let end = offset()?;
                let range = start..end;
                match value {
                    String(s) => rune_slice(s, start, end).map(|part| String(part.into())),
                    Bytes(b) => b.get(range).map(|part| Bytes(part.into())),
                    Seq(xs) => xs.get(range).map(|part| Seq(part.into())),
                    _ => unreachable!("checked slice operand"),
                }
                .ok_or_else(|| format!("slice {start}..{end} is out of bounds"))?
            }
            (Self::IsOk, Result(result)) => Bool(result.is_ok()),
            (Self::IoTextOk, String(text)) => Scalar::ok(String(text.clone())),
            (Self::GetOr, Result(result)) => {
                let Some(String(fallback)) = extra.next() else {
                    unreachable!("checked String fallback");
                };
                result.as_deref().cloned().unwrap_or(String(fallback))
            }
            (Self::ErrorOffset, Result(Err(error))) => match error.as_ref() {
                Utf8Error(offset) => Int(*offset as i64),
                _ => unreachable!("checked Utf8Error"),
            },
            (Self::ErrorOffset, Result(Ok(_))) => {
                return Err("successful UTF-8 decode has no error offset".into());
            }
            _ => unreachable!("checked text operation"),
        })
    }
}

fn byte_offsets(starts: impl Iterator<Item = usize>, end: usize) -> Arc<[Scalar]> {
    starts
        .chain([end])
        .map(|at| Scalar::Int(at as i64))
        .collect()
}

fn rune_slice(text: &str, start: usize, end: usize) -> Option<&str> {
    let count = end.checked_sub(start)?;
    let mut boundaries = text.char_indices().map(|(i, _)| i).chain([text.len()]);
    let first = boundaries.nth(start)?;
    let last = if count == 0 {
        first
    } else {
        boundaries.nth(count - 1)?
    };
    Some(&text[first..last])
}

pub(super) fn input(kind: &Kind, value: &serde_json::Value) -> Result<Scalar, String> {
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
                        .map(|value| (name.clone(), value))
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
        | Kind::Transition(_) => {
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
