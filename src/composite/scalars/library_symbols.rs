//! Which functions of the runtime a plan needs in its second run (bn-ox7c5). The build
//! provides these, and the evaluator asks for them before it starts, so neither side has
//! a list of its own. `library_table.rs` calls them.
use super::{Plan, Scalar, ScalarOp, StreamOp, TextOp};
use std::collections::BTreeSet;

const RELEASE_TEXT: &str = "nc_utf8_release_v1";
const RELEASE_INTS: &str = "nc_seq_i64_release_v1";

/// The functions of `std.math` that `f64Call` names, and the symbol of each.
const NUMBERS: [(&str, &str); 14] = [
    ("acos", "nc_f64_acos_v1"),
    ("asin", "nc_f64_asin_v1"),
    ("atan", "nc_f64_atan_v1"),
    ("atan2", "nc_f64_atan2_v1"),
    ("cos", "nc_f64_cos_v1"),
    ("exp", "nc_f64_exp_v1"),
    ("ln", "nc_f64_ln_v1"),
    ("log10", "nc_f64_log10_v1"),
    ("log2", "nc_f64_log2_v1"),
    ("power", "nc_f64_power_v1"),
    ("remainder", "nc_f64_remainder_v1"),
    ("sin", "nc_f64_sin_v1"),
    ("tan", "nc_f64_tan_v1"),
    ("tanh", "nc_f64_tanh_v1"),
];
/// The properties that `unicodeIs` names. White space needs no function.
const PROPERTIES: [(&str, &[&str]); 4] = [
    ("letter", &["nc_unicode_is_letter_v1"]),
    ("upper", &["nc_unicode_is_upper_v1"]),
    ("lower", &["nc_unicode_is_lower_v1"]),
    ("space", &[]),
];

/// What an operation on texts calls. `name` is its operand that names a function, if
/// that is a constant, as it is wherever the library uses one. This has no arm for the
/// rest, so that a new operation needs a decision here.
fn text(op: TextOp, name: Option<&str>) -> Vec<&'static str> {
    use TextOp::*;
    match op {
        Lower => vec!["nc_unicode_lower_v1", RELEASE_TEXT],
        Upper => vec!["nc_unicode_upper_v1", RELEASE_TEXT],
        Normalize => vec!["nc_unicode_normalize_v1", RELEASE_TEXT],
        Graphemes | GraphemeOffsets => vec!["nc_unicode_grapheme_offsets_v1", RELEASE_INTS],
        Is => (PROPERTIES.iter())
            .filter(|(known, _)| name.is_none_or(|name| name == *known))
            .flat_map(|(_, symbols)| symbols.iter().copied())
            .collect(),
        RealCall => (NUMBERS.iter())
            .filter(|(known, _)| name.is_none_or(|name| name == *known))
            .map(|&(_, symbol)| symbol)
            .collect(),
        Encode | Decode | DecodeLossy | Sha256Hex | ToRunes | FromRunes | RuneIds | IntAnd
        | Words | Trim | ScalarOffsets | SliceBytes | SplitLiteral | JoinLiteral | RegexSpans
        | RealFromDecimal | Length | Index | Slice | ConcatSeq | BadSegmentOffset | Stack
        | Filter | EqualEach | Sort | SortBy | Reverse | Distinct | Reduce(_) | IsOk | IoTextOk
        | GetOr | ErrorOffset | ByteStorage(_) | Table(_) | Json(_) | Schema(_) | Random(_) => {
            vec![]
        }
    }
}

fn stream(op: &StreamOp) -> Vec<&'static str> {
    use StreamOp::*;
    match op {
        // It counts words in lower case.
        WordFrequencies(_) => text(TextOp::Lower, None),
        From | File { .. } | Unfold(_) | Map(_) | Item | State | Take(_) | Cancel => vec![],
    }
}

/// The symbol of a function that `f64Call` names.
pub(super) fn number(name: &str) -> Option<&'static str> {
    let found = NUMBERS.iter().find(|(known, _)| *known == name)?;
    Some(found.1)
}

impl Plan {
    /// Everything that this plan and the functions in it call.
    pub(crate) fn library_symbols(&self) -> BTreeSet<&'static str> {
        let mut found = BTreeSet::new();
        for step in &self.steps {
            match &step.op {
                ScalarOp::Text(op, args) => {
                    let named = args[0].and_then(|slot| slot.checked_sub(1));
                    let name = named.and_then(|index| match &self.steps[index].op {
                        ScalarOp::Constant(Scalar::String(name), _) => Some(&**name),
                        _ => None,
                    });
                    found.extend(text(*op, name));
                }
                ScalarOp::Stream(op) => found.extend(stream(op)),
                _ => {}
            }
        }
        for function in &self.recursive {
            found.extend(function.plan().library_symbols());
        }
        found
    }
}
