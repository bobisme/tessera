use super::runtime::{Kind, Scalar};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug)]
pub(crate) enum TextOp {
    Encode,
    Decode,
    DecodeLossy,
    ToRunes,
    FromRunes,
    Graphemes,
    Length,
    Index,
    Slice,
    IsOk,
    GetOr,
    ErrorOffset,
}

impl TextOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "encodeUtf8" => Self::Encode,
            "decodeUtf8" => Self::Decode,
            "decodeUtf8Lossy" => Self::DecodeLossy,
            "toRunes" => Self::ToRunes,
            "fromRunes" => Self::FromRunes,
            "graphemes" => Self::Graphemes,
            "length" => Self::Length,
            "slice" => Self::Slice,
            "isOk" => Self::IsOk,
            "utf8Or" => Self::GetOr,
            "utf8ErrorOffset" => Self::ErrorOffset,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Encode => "encodeUtf8",
            Self::Decode => "decodeUtf8",
            Self::DecodeLossy => "decodeUtf8Lossy",
            Self::ToRunes => "toRunes",
            Self::FromRunes => "fromRunes",
            Self::Graphemes => "graphemes",
            Self::Length => "length",
            Self::Index => "index",
            Self::Slice => "slice",
            Self::IsOk => "isOk",
            Self::GetOr => "utf8Or",
            Self::ErrorOffset => "utf8ErrorOffset",
        }
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::Slice => 3,
            Self::Index | Self::GetOr => 2,
            _ => 1,
        }
    }

    pub(super) fn bounds(self) -> bool {
        matches!(self, Self::Index | Self::Slice)
    }

    pub(super) fn kind(
        self,
        value: Kind,
        extras: impl Iterator<Item = Kind>,
    ) -> Result<Kind, String> {
        use Kind::*;
        let valid = match self {
            Self::Index | Self::Slice => extras.into_iter().all(Kind::integer),
            Self::GetOr => extras.into_iter().eq([String]),
            _ => true,
        };
        if !valid {
            return Err(match self {
                Self::GetOr => "utf8Or expects a String fallback".into(),
                _ => format!("{} expects Int offsets", self.name()),
            });
        }
        Ok(match (self, value) {
            (Self::Encode, String) => Bytes,
            (Self::Decode, Bytes) => Utf8Result,
            (Self::DecodeLossy, Bytes) => String,
            (Self::ToRunes, String) => Runes,
            (Self::FromRunes, Runes) => String,
            (Self::Graphemes, String) => Graphemes,
            (Self::Length, String | Bytes | Runes | Graphemes) => Kind::INT,
            (Self::Index, String | Runes) => Rune,
            (Self::Index, Bytes) => Kind::BYTE,
            (Self::Index, Graphemes) => String,
            (Self::Slice, String | Bytes | Runes | Graphemes) => value,
            (Self::IsOk, Utf8Result) => Bool,
            (Self::GetOr, Utf8Result) => String,
            (Self::ErrorOffset, Utf8Result) => Kind::INT,
            _ => return Err(format!("{} does not accept {value}", self.name())),
        })
    }

    pub(super) fn apply(
        self,
        value: &Scalar,
        mut extra: impl Iterator<Item = Scalar>,
    ) -> Result<Scalar, String> {
        use Scalar::*;
        let mut offset = || {
            let Some(Int(i)) = extra.next() else {
                unreachable!("checked Int offset");
            };
            usize::try_from(i).map_err(|_| format!("offset {i} is out of bounds"))
        };
        Ok(match (self, value) {
            (Self::Encode, String(s)) => Bytes(s.as_bytes().into()),
            (Self::Decode, Bytes(b)) => Utf8Result(
                std::str::from_utf8(b)
                    .map(Arc::from)
                    .map_err(|error| error.valid_up_to()),
            ),
            (Self::DecodeLossy, Bytes(b)) => {
                String(std::string::String::from_utf8_lossy(b).as_ref().into())
            }
            (Self::ToRunes, String(s)) => Runes(s.chars().collect()),
            (Self::FromRunes, Runes(rs)) => {
                String(rs.iter().collect::<std::string::String>().into())
            }
            (Self::Graphemes, String(s)) => Graphemes(s.graphemes(true).map(Arc::from).collect()),
            (Self::Length, String(s)) => Int(s.chars().count() as i64),
            (Self::Length, Bytes(b)) => Int(b.len() as i64),
            (Self::Length, Runes(rs)) => Int(rs.len() as i64),
            (Self::Length, Graphemes(gs)) => Int(gs.len() as i64),
            (Self::Index, _) => {
                let index = offset()?;
                match value {
                    String(s) => s.chars().nth(index).map(Rune),
                    Bytes(b) => b.get(index).map(|&byte| Int(i64::from(byte))),
                    Runes(rs) => rs.get(index).copied().map(Rune),
                    Graphemes(gs) => gs.get(index).cloned().map(String),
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
                    Runes(rs) => rs.get(range).map(|part| Runes(part.into())),
                    Graphemes(gs) => gs.get(range).map(|part| Graphemes(part.into())),
                    _ => unreachable!("checked slice operand"),
                }
                .ok_or_else(|| format!("slice {start}..{end} is out of bounds"))?
            }
            (Self::IsOk, Utf8Result(result)) => Bool(result.is_ok()),
            (Self::GetOr, Utf8Result(result)) => {
                let Some(String(fallback)) = extra.next() else {
                    unreachable!("checked String fallback");
                };
                String(result.clone().unwrap_or(fallback))
            }
            (Self::ErrorOffset, Utf8Result(Err(offset))) => Int(*offset as i64),
            (Self::ErrorOffset, Utf8Result(Ok(_))) => {
                return Err("successful UTF-8 decode has no error offset".into());
            }
            _ => unreachable!("checked text operation"),
        })
    }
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

pub(super) fn input(kind: Kind, value: &serde_json::Value) -> Result<Scalar, String> {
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
        Kind::Runes => value.as_array().and_then(|items| {
            items
                .iter()
                .map(rune)
                .collect::<Option<_>>()
                .map(Scalar::Runes)
        }),
        Kind::Graphemes => value.as_array().and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(Arc::from))
                .collect::<Option<_>>()
                .map(Scalar::Graphemes)
        }),
        Kind::Utf8Result => {
            return Err("UTF-8 decode results must be constructed by decodeUtf8".into());
        }
        Kind::Unit if value.is_null() => Some(Scalar::Unit),
        Kind::Unit => None,
        kind if value.is_number() || value.is_boolean() => {
            return super::runtime::input(kind, &value.to_string()).map_err(|_| expected());
        }
        _ => None,
    };
    scalar.ok_or_else(expected)
}
