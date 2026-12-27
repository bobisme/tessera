//! The evaluator in a native program calls the functions of the runtime where `run`
//! calls a crate (bn-ox7c5). Both have to give the same, for every character and for
//! numbers at the edges. Here the two versions of `library` are side by side, over the
//! sources of the runtime.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#![allow(dead_code)] // The runtime has more than these functions.

#[path = "../src/composite/scalars/f64_math.rs"]
mod f64_math;
#[path = "../src/composite/scalars/library.rs"]
mod library;
#[path = "../src/composite/scalars/library_table.rs"]
mod library_table;
/// What `library_table` takes from its neighbour, which needs the plan.
mod library_symbols {
    pub fn number(name: &str) -> Option<&'static str> {
        const SYMBOLS: [&str; 14] = [
            "nc_f64_acos_v1",
            "nc_f64_asin_v1",
            "nc_f64_atan_v1",
            "nc_f64_atan2_v1",
            "nc_f64_cos_v1",
            "nc_f64_exp_v1",
            "nc_f64_ln_v1",
            "nc_f64_log10_v1",
            "nc_f64_log2_v1",
            "nc_f64_power_v1",
            "nc_f64_remainder_v1",
            "nc_f64_sin_v1",
            "nc_f64_tan_v1",
            "nc_f64_tanh_v1",
        ];
        let symbol = format!("nc_f64_{name}_v1");
        SYMBOLS.into_iter().find(|known| *known == symbol)
    }
}

#[path = "../runtime/native_cpu"]
mod runtime {
    pub mod f64_math_v1;
    pub mod graphemes_v1;
    pub mod rows_v1;
    pub mod sequence_i64_v1;
    pub mod unicode_v1;
    pub mod utf8_v1;
    pub use utf8_v1 as utf8;
}

use library_table::Function;
use runtime::{f64_math_v1::*, graphemes_v1::*, sequence_i64_v1::*, unicode_v1::*, utf8_v1::*};

macro_rules! provider {
    ($($symbol:ident)*) => {
        fn provider(symbol: &str) -> Option<Function> {
            match symbol {
                $(stringify!($symbol) => Some($symbol),)*
                _ => None,
            }
        }
    };
}
provider! {
    nc_f64_acos_v1 nc_f64_asin_v1 nc_f64_atan_v1 nc_f64_atan2_v1
    nc_f64_cos_v1 nc_f64_exp_v1 nc_f64_ln_v1 nc_f64_log10_v1
    nc_f64_log2_v1 nc_f64_power_v1 nc_f64_remainder_v1 nc_f64_sin_v1
    nc_f64_tan_v1 nc_f64_tanh_v1 nc_unicode_lower_v1 nc_unicode_upper_v1
    nc_unicode_is_letter_v1 nc_unicode_is_upper_v1 nc_unicode_is_lower_v1 nc_unicode_normalize_v1
    nc_unicode_grapheme_offsets_v1 nc_utf8_release_v1 nc_seq_i64_release_v1
}

fn provide() {
    library_table::provide(provider, []).unwrap();
}

/// Short texts, whose characters affect each other, and one with every character.
fn texts() -> Vec<String> {
    let mut texts: Vec<_> = [
        "",
        "Straße ΑΣ. ﬁ",
        "e\u{301}\u{323}👩‍👧🇩🇪🇫\r\n",
        "\u{1100}\u{1161}\u{11a8}ŉ\0",
    ]
    .map(String::from)
    .into();
    texts.push(('\0'..=char::MAX).collect());
    texts.push(
        ('\0'..=char::MAX)
            .flat_map(|ch| [ch, 'Σ', '\u{301}'])
            .collect(),
    );
    texts
}

#[test]
fn texts_are_the_same() {
    provide();
    for text in texts() {
        assert!(library::lower(&text) == library_table::lower(&text));
        assert!(library::upper(&text) == library_table::upper(&text));
        for form in -1..5 {
            assert!(library::normalize(form, &text) == library_table::normalize(form, &text));
        }
        let parts = |parts: Vec<&str>| parts.concat() == text;
        let (a, b) = (
            library::graphemes(&text).unwrap(),
            library_table::graphemes(&text).unwrap(),
        );
        let (a, b): (Vec<_>, Vec<_>) = (a.collect(), b.collect());
        assert!(a == b && parts(a));
        let a = library::grapheme_starts(&text).unwrap();
        assert!(a.eq(library_table::grapheme_starts(&text).unwrap()));
    }
    // Everything that the functions returned was released.
    let (made, released) = utf8_v1_counts();
    assert!(made > 0 && made == released, "{made} {released}");
}

fn utf8_v1_counts() -> (usize, usize) {
    runtime::utf8_v1::accounting::counts()
}

#[test]
fn properties_are_the_same() {
    provide();
    for property in ["letter", "upper", "lower", "space", "digit"] {
        for ch in '\0'..=char::MAX {
            assert_eq!(
                library::is(property, ch),
                library_table::is(property, ch),
                "{property} {ch:?}"
            );
        }
    }
}

#[test]
fn numbers_and_their_failures_are_the_same() {
    provide();
    let edges = [
        0.0,
        -0.0,
        0.5,
        1.0,
        -1.0,
        2.5,
        1e-300,
        709.8,
        -745.2,
        1e22,
        1e300,
        f64::MAX,
        f64::MIN_POSITIVE,
        std::f64::consts::PI,
    ];
    let names = [
        "acos",
        "asin",
        "atan",
        "atan2",
        "cos",
        "exp",
        "ln",
        "log10",
        "log2",
        "power",
        "remainder",
        "sin",
        "tan",
        "tanh",
    ];
    let mut failed = 0;
    for name in names {
        for first in edges {
            for second in edges {
                let bits = |found: Result<f64, String>| found.map(f64::to_bits);
                let run = bits(library::real(name, first, second));
                failed += usize::from(run.is_err());
                assert_eq!(
                    run,
                    bits(library_table::real(name, first, second)),
                    "{name} {first} {second}"
                );
            }
        }
    }
    assert!(failed > 100, "{failed}");
}
