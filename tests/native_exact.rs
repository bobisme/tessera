//! Elementwise arithmetic between F64 items and an Int, in packaged Cranelift
//! and LLVM builds. An Int that always converts exactly never warns, in any
//! evaluator (bn-eqt4).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each, text};

const ITEMS: &[&str] = &["[[1,2]]", "[[]]", "[[1e308,-0.0]]", "[[0]]"];

fn build<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    Program {
        stock: false,
        ..packaged.program(name, source)
    }
}

#[test]
fn a_length_or_a_small_range_converts() {
    let seq = |body: &str| format!("main(xs) : Seq F64 → Seq F64 ← {body}\n");
    let ranged = |body: &str| {
        format!(
            "main(xs, k) : Seq F64 × Int[-9007199254740992..9007199254740992] → Seq F64 ← {body}\n"
        )
    };
    let edges: &[&str] = &["[[0.5,3],9007199254740992]", "[[0.5,3],-9007199254740992]"];
    let cases: &[(&str, String, &[&str])] = &[
        ("length", seq("xs ÷ length(xs)"), ITEMS),
        ("left", seq("length(xs) ÷ xs"), ITEMS),
        ("less", seq("xs × (1 - 2 × length(xs))"), ITEMS),
        ("named", seq("\n  n ← length(xs) - 1\n  xs ÷ n"), ITEMS),
        ("edge", seq("xs × 9007199254740992"), ITEMS),
        ("range", ranged("xs × k"), edges),
        (
            "vector",
            "main(a) : Vec F64 n → Bool ← sum(a ÷ length(a)) > 1\n".into(),
            &["[[1,2]]", "[[]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}

/// Native builds refused these until bn-1vu9o, because `run` may warn about
/// them. Now they convert as `run` does, with the same warning, so each has an
/// input that warns. `partly` and `below` have one that does not, too.
#[test]
fn any_other_int_converts_and_may_warn() {
    let real = "main(xs, k) : Seq F64 × Int → Seq F64 ←";
    let ints = "main(xs, ys) : Seq Int × Seq Int → Seq F64 ←";
    // The Int that each input warns about, if any.
    type Inputs = &'static [(&'static str, Option<&'static str>)];
    let cases: &[(&str, String, Inputs)] = &[
        (
            "number",
            format!("{real} xs × k\n"),
            &[
                ("[[1],2]", None),
                ("[[1,0.5],9007199254740993]", Some("9007199254740993")),
                ("[[1],-9223372036854775808]", Some("-9223372036854775808")),
                ("[[],9007199254740993]", None),
                ("[[1e308],9007199254740993]", None),
            ],
        ),
        (
            "constant",
            format!("{real} 9007199254740993 - xs\n"),
            &[("[[1],2]", Some("9007199254740993")), ("[[],2]", None)],
        ),
        (
            "past",
            format!("{real} xs + (length(xs) + 9007199254740992)\n"),
            &[("[[1],2]", Some("9007199254740993")), ("[[],2]", None)],
        ),
        (
            "below",
            format!("{real} xs + (-9007199254740992 - length(xs))\n"),
            &[("[[1],2]", Some("-9007199254740993")), ("[[],2]", None)],
        ),
        (
            "partly",
            format!("{real} xs + (length(xs) - k)\n"),
            &[
                ("[[1],2]", None),
                ("[[1],-9007199254740991]", None),
                ("[[1],-9007199254740992]", Some("9007199254740993")),
                ("[[1],9007199254740994]", Some("-9007199254740993")),
                ("[[1],-9223372036854775807]", None),
            ],
        ),
        (
            "sequence",
            format!("{ints} xs ÷ length(xs)\n"),
            &[
                ("[[1],[2]]", None),
                (
                    "[[1,9007199254740993,9007199254740995],[]]",
                    Some("9007199254740993"),
                ),
                ("[[],[]]", None),
            ],
        ),
        (
            "both",
            format!("{ints} xs ÷ ys\n"),
            &[
                ("[[1],[2]]", None),
                ("[[1,2],[3,9007199254740993]]", Some("9007199254740993")),
                (
                    "[[1,9007199254740995],[9007199254740993,3]]",
                    Some("9007199254740993"),
                ),
                ("[[9007199254740993],[0]]", None),
                ("[[9007199254740993],[1,2]]", None),
            ],
        ),
        (
            "vector",
            "main(a, b) : Vec F64 n × Vec Int n → Bool ← sum(a × b) > 3\n".into(),
            &[
                ("[[1],[2]]", None),
                ("[[1,1],[2,-9007199254740993]]", Some("-9007199254740993")),
                ("[[],[]]", None),
            ],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let cases: Vec<_> = inputs.iter().map(|&(input, _)| ("", input)).collect();
        let found = packaged.compare(&build(&packaged, name, source), &cases);
        for ((input, warned), output) in inputs.iter().zip(&found) {
            let errors = text(&output.stderr);
            match warned {
                Some(int) => {
                    let warning = format!("Int {int} may lose precision");
                    assert_eq!(
                        errors.matches("may lose").count(),
                        1,
                        "{name} {input}: {errors}"
                    );
                    assert!(errors.contains(&warning), "{name} {input}: {errors}");
                }
                None => assert!(!errors.contains("may lose"), "{name} {input}: {errors}"),
            }
        }
    });
}

/// A conversion that the program writes never warns.
#[test]
fn written_conversions_build() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "number",
            "main(xs, k) : Seq F64 × Int → Seq F64 ← xs × toF64(k)\n",
            &["[[0.5],9007199254740993]"],
        ),
        (
            "both",
            "main(xs, ys) : Seq Int × Seq Int → Seq F64 ← map(toF64, xs) ÷ map(toF64, ys)\n",
            &["[[1,2],[2,3]]", "[[1,2],[2,0]]", "[[1],[2,3]]"],
        ),
        (
            "vector",
            "main(a, b) : Vec F64 n × Vec Int n → Bool ← sum(a × stack(map(toF64, b))) > 3\n",
            &["[[1,2],[3,4]]", "[[],[]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}
