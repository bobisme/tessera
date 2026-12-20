use super::JsonExample;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Feature {
    EmptyBytes,
    OneByte,
    TwoBytes,
    ThreeBytes,
    FourBytes,
    ErrorAfterPrefix,
    InvalidLead,
    InvalidContinuation,
    TruncatedSequence,
    OverlongEncoding,
    SurrogateEncoding,
    AboveUnicodeRange,
    TextRoundTrip,
    EmptyText,
    SingleScalarText,
    AsciiOnlyText,
    NonAsciiOnlyText,
    MixedWidthText,
    JsonEscapedText,
    JsonWrongOuterType,
    JsonMissingArgument,
    JsonWrongByteType,
    JsonByteAboveRange,
    JsonNegativeByte,
    JsonFractionalByte,
    JsonIsolatedSurrogate,
    JsonTrailingData,
}

impl Feature {
    pub(super) const ALL: [Self; 27] = [
        Self::EmptyBytes,
        Self::OneByte,
        Self::TwoBytes,
        Self::ThreeBytes,
        Self::FourBytes,
        Self::ErrorAfterPrefix,
        Self::InvalidLead,
        Self::InvalidContinuation,
        Self::TruncatedSequence,
        Self::OverlongEncoding,
        Self::SurrogateEncoding,
        Self::AboveUnicodeRange,
        Self::TextRoundTrip,
        Self::EmptyText,
        Self::SingleScalarText,
        Self::AsciiOnlyText,
        Self::NonAsciiOnlyText,
        Self::MixedWidthText,
        Self::JsonEscapedText,
        Self::JsonWrongOuterType,
        Self::JsonMissingArgument,
        Self::JsonWrongByteType,
        Self::JsonByteAboveRange,
        Self::JsonNegativeByte,
        Self::JsonFractionalByte,
        Self::JsonIsolatedSurrogate,
        Self::JsonTrailingData,
    ];
}

// Decode in terms of the UTF-8 grammar (RFC 3629), without using the
// production decoder or std's UTF-8 validator to decide validity or offsets.
pub(super) fn bytes_expected(bytes: &[u8]) -> (Result<String, usize>, BTreeSet<Feature>) {
    use Feature::*;
    let mut features = BTreeSet::new();
    let mut text = String::new();
    let mut offset = 0;
    if bytes.is_empty() {
        features.insert(EmptyBytes);
    }
    while offset < bytes.len() {
        match read_scalar(&bytes[offset..]) {
            Ok((scalar, width)) => {
                text.push(scalar);
                features.insert([OneByte, TwoBytes, ThreeBytes, FourBytes][width - 1]);
                offset += width;
            }
            Err(feature) => {
                if offset != 0 {
                    features.insert(ErrorAfterPrefix);
                }
                features.insert(feature);
                return (Err(offset), features);
            }
        }
    }
    (Ok(text), features)
}

fn read_scalar(bytes: &[u8]) -> Result<(char, usize), Feature> {
    use Feature::*;
    let lead = bytes[0];
    let (width, mask, second) = match lead {
        0x00..=0x7f => return Ok((char::from(lead), 1)),
        0xc0..=0xc1 => return Err(OverlongEncoding),
        0xc2..=0xdf => (2, 0x1f, 0x80..=0xbf),
        0xe0 => (3, 0x0f, 0xa0..=0xbf),
        0xe1..=0xec | 0xee..=0xef => (3, 0x0f, 0x80..=0xbf),
        0xed => (3, 0x0f, 0x80..=0x9f),
        0xf0 => (4, 0x07, 0x90..=0xbf),
        0xf1..=0xf3 => (4, 0x07, 0x80..=0xbf),
        0xf4 => (4, 0x07, 0x80..=0x8f),
        0xf5..=0xf7 => return Err(AboveUnicodeRange),
        _ => return Err(InvalidLead),
    };
    let mut scalar = u32::from(lead & mask);
    for i in 1..width {
        let &byte = bytes.get(i).ok_or(TruncatedSequence)?;
        if !(0x80..=0xbf).contains(&byte) {
            return Err(InvalidContinuation);
        }
        if i == 1 && !second.contains(&byte) {
            return Err(match lead {
                0xe0 | 0xf0 => OverlongEncoding,
                0xed => SurrogateEncoding,
                0xf4 => AboveUnicodeRange,
                _ => InvalidContinuation,
            });
        }
        scalar = scalar * 64 + u32::from(byte - 128);
    }
    Ok((char::from_u32(scalar).ok_or(SurrogateEncoding)?, width))
}

pub(super) fn text_expected(chars: &[char]) -> String {
    let mut bytes = Vec::new();
    for &ch in chars {
        let n = ch as u32;
        let tail = |shift| (0x80u32 | ((n >> shift) & 0x3fu32)) as u8;
        match n {
            0..=0x7f => bytes.push(n as u8),
            0x80..=0x7ff => bytes.extend([0xc0 | (n >> 6) as u8, tail(0)]),
            0x800..=0xffff => bytes.extend([0xe0 | (n >> 12) as u8, tail(6), tail(0)]),
            _ => bytes.extend([0xf0 | (n >> 18) as u8, tail(12), tail(6), tail(0)]),
        }
    }
    let text = chars.iter().collect::<String>();
    format!("⟨bytes: {bytes:?}, decoded: Ok({text:?}), runes: {text:?}⟩")
}

pub(super) fn text_features(chars: &[char]) -> BTreeSet<Feature> {
    use Feature::*;
    let mut features = BTreeSet::from([TextRoundTrip]);
    match chars {
        [] => {
            features.insert(EmptyText);
        }
        [_] => {
            features.insert(SingleScalarText);
        }
        _ => {}
    }
    if !chars.is_empty() {
        let ascii = chars.iter().filter(|ch| ch.is_ascii()).count();
        features.insert(if ascii == chars.len() {
            AsciiOnlyText
        } else if ascii == 0 {
            NonAsciiOnlyText
        } else {
            MixedWidthText
        });
    }
    features
}

pub(super) fn json_example(example: JsonExample) -> (&'static str, Feature) {
    use Feature::*;
    match example {
        JsonExample::EscapedText => (r#"["\u0000\n\"\\\u03bb\ud83d\ude42"]"#, JsonEscapedText),
        JsonExample::WrongOuterType => (r#"{"bytes":[]}"#, JsonWrongOuterType),
        JsonExample::MissingArgument => ("[]", JsonMissingArgument),
        JsonExample::WrongByteType => (r#"[["7"]]"#, JsonWrongByteType),
        JsonExample::ByteAboveRange => ("[[256]]", JsonByteAboveRange),
        JsonExample::NegativeByte => ("[[-1]]", JsonNegativeByte),
        JsonExample::FractionalByte => ("[[1.5]]", JsonFractionalByte),
        JsonExample::IsolatedSurrogate => (r#"["\ud800"]"#, JsonIsolatedSurrogate),
        JsonExample::TrailingData => ("[[]] null", JsonTrailingData),
    }
}
