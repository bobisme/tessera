//! Elementwise arithmetic between Real items and an Int that always converts
//! exactly (bn-eqt4), in packaged Cranelift and LLVM builds. Such a conversion
//! never warns, in any evaluator.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};

const ITEMS: &[&str] = &["[[1,2]]", "[[]]", "[[1e308,-0.0]]", "[[0]]"];

fn build<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    Program {
        stock: false,
        ..packaged.program(name, source)
    }
}

#[test]
fn a_length_or_a_small_range_converts() {
    let seq = |body: &str| format!("main(xs) : Seq Real → Seq Real ← {body}\n");
    let ranged = |body: &str| {
        format!(
            "main(xs, k) : Seq Real × Int[-9007199254740992..9007199254740992] → Seq Real ← {body}\n"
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
            "main(a) : Vec Real n → Bool ← sum(a ÷ length(a)) > 1\n".into(),
            &["[[1,2]]", "[[]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}

/// `run` may warn about these, so a native build names the conversion to write.
#[test]
fn any_other_int_needs_a_conversion() {
    let real = "main(xs, k) : Seq Real × Int → Seq Real ←";
    let ints = "main(xs, ys) : Seq Int × Seq Int → Seq Real ←";
    let cases: &[(&str, String, &str, &str, &str)] = &[
        (
            "number",
            format!("{real} xs × k\n"),
            "[[1],2]",
            "multiply",
            "write `toReal(x)` on the right",
        ),
        (
            "constant",
            format!("{real} 9007199254740993 - xs\n"),
            "[[1],2]",
            "subtract",
            "write `toReal(x)` on the left",
        ),
        (
            "past",
            format!("{real} xs + (length(xs) + 9007199254740992)\n"),
            "[[1],2]",
            "add",
            "write `toReal(x)` on the right",
        ),
        (
            "below",
            format!("{real} xs + (-9007199254740992 - length(xs))\n"),
            "[[1],2]",
            "add",
            "write `toReal(x)` on the right",
        ),
        (
            "partly",
            format!("{real} xs + (length(xs) - k)\n"),
            "[[1],2]",
            "add",
            "write `toReal(x)` on the right",
        ),
        (
            "sequence",
            format!("{ints} xs ÷ length(xs)\n"),
            "[[1],[2]]",
            "divide",
            "write `map(toReal, xs)` on the left",
        ),
        (
            "both",
            format!("{ints} xs ÷ ys\n"),
            "[[1],[2]]",
            "divide",
            "write `map(toReal, xs)` on the left and `map(toReal, xs)` on the right",
        ),
        (
            "vector",
            "main(a, b) : Vec Real n × Vec Int n → Bool ← sum(a × b) > 3\n".into(),
            "[[1],[2]]",
            "multiply",
            "write `stack(map(toReal, xs))` on the right",
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, input, operation, repair)| {
        let program = build(&packaged, name, source);
        packaged.refuses(&program, ("", input), (operation, repair));
    });
}

/// What the messages above say to write.
#[test]
fn the_conversions_build() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "number",
            "main(xs, k) : Seq Real × Int → Seq Real ← xs × toReal(k)\n",
            &["[[0.5],9007199254740993]"],
        ),
        (
            "both",
            "main(xs, ys) : Seq Int × Seq Int → Seq Real ← map(toReal, xs) ÷ map(toReal, ys)\n",
            &["[[1,2],[2,3]]", "[[1,2],[2,0]]", "[[1],[2,3]]"],
        ),
        (
            "vector",
            "main(a, b) : Vec Real n × Vec Int n → Bool ← sum(a × stack(map(toReal, b))) > 3\n",
            &["[[1,2],[3,4]]", "[[],[]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}
