//! What the operations on texts and F64 take from other crates. The evaluator in a
//! native program has `library_table.rs` instead, which calls the functions that the
//! program contains already (bn-ox7c5). A change here is needed there too.
use super::f64_math;
use icu_casemap::CaseMapper;
use icu_locale_core::LanguageIdentifier;
use icu_properties::{
    CodePointSetData,
    props::{Alphabetic, Lowercase, Uppercase, WhiteSpace},
};
use std::borrow::Cow;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

#[inline(always)]
pub(super) fn lower(text: &str) -> Result<Cow<'_, str>, String> {
    Ok(CaseMapper::new().lowercase_to_string(text, &LanguageIdentifier::UNKNOWN))
}

#[inline(always)]
pub(super) fn upper(text: &str) -> Result<Cow<'_, str>, String> {
    Ok(CaseMapper::new().uppercase_to_string(text, &LanguageIdentifier::UNKNOWN))
}

/// Whether a character has a property.
#[inline(always)]
pub(super) fn is(property: &str, ch: char) -> Result<bool, String> {
    Ok(match property {
        "letter" => CodePointSetData::new::<Alphabetic>().contains(ch),
        "upper" => CodePointSetData::new::<Uppercase>().contains(ch),
        "lower" => CodePointSetData::new::<Lowercase>().contains(ch),
        "space" => CodePointSetData::new::<WhiteSpace>().contains(ch),
        _ => return Err("unknown Unicode property".into()),
    })
}

/// NFC, NFD, NFKC or NFKD.
#[inline(always)]
pub(super) fn normalize(form: i64, text: &str) -> Result<String, String> {
    Ok(match form {
        0 => text.nfc().collect(),
        1 => text.nfd().collect(),
        2 => text.nfkc().collect(),
        3 => text.nfkd().collect(),
        _ => return Err("unknown Unicode normalization form".into()),
    })
}

/// The extended graphemes.
#[inline(always)]
pub(super) fn graphemes(text: &str) -> Result<impl Iterator<Item = &str>, String> {
    Ok(text.graphemes(true))
}

/// Where each of them starts.
#[inline(always)]
pub(super) fn grapheme_starts(text: &str) -> Result<impl Iterator<Item = usize>, String> {
    Ok(text.grapheme_indices(true).map(|(at, _)| at))
}

/// What `f64Call` names. A function of one number takes the second.
#[inline(always)]
pub(super) fn real(name: &str, first: f64, second: f64) -> Result<f64, String> {
    let (value, two) = match name {
        "power" => (f64_math::power(first, second), true),
        "atan2" => (f64_math::atan2(first, second), true),
        "remainder" => {
            let value = f64_math::remainder(first, second);
            return f64_math::checked(value, || format!("the remainder of {first} and {second}"));
        }
        "exp" => (f64_math::exp(second), false),
        "ln" => (f64_math::ln(second), false),
        "log2" => (f64_math::log2(second), false),
        "log10" => (f64_math::log10(second), false),
        "sin" => (f64_math::sin(second), false),
        "cos" => (f64_math::cos(second), false),
        "tan" => (f64_math::tan(second), false),
        "asin" => (f64_math::asin(second), false),
        "acos" => (f64_math::acos(second), false),
        "atan" => (f64_math::atan(second), false),
        "tanh" => (f64_math::tanh(second), false),
        _ => return Err("unknown function of an F64".into()),
    };
    f64_math::checked(value, || match two {
        true => format!("{name}({first}, {second})"),
        false => format!("{name}({second})"),
    })
}
