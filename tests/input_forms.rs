//! A program reads its input the same way whichever evaluator its body needs
//! and however it is built (bn-uic0). Every signature here has a body for the
//! array evaluators and one for the scalar evaluator, which must print the
//! same in `run`, stock Rust and packaged Cranelift and LLVM builds.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each, text};

/// `--dims`, the input, and the printed result or the message.
type Input = (
    &'static str,
    &'static str,
    Result<&'static str, &'static str>,
);

fn verify(signature: &str, bodies: &[&str], inputs: &[Input]) {
    let packaged = Packaged::new();
    let programs: Vec<_> = bodies.iter().enumerate().collect();
    each(&programs, |(at, body)| {
        let source = format!("main{signature} ← {body}\n");
        let name = format!("body-{at}");
        let program = packaged.program(&name, &source);
        let cases: Vec<_> = inputs
            .iter()
            .map(|&(dims, input, _)| (dims, input))
            .collect();
        for (&(dims, input, expected), run) in inputs.iter().zip(packaged.compare(&program, &cases))
        {
            let context = format!("{source}{dims:?} {input:?}: {run:?}");
            match expected {
                Ok(printed) => assert_eq!(text(&run.stdout).trim_end(), printed, "{context}"),
                Err(why) => assert_eq!(diagnostic(&run)["message"], why, "{context}"),
            }
        }
    });
}

const AMBIGUOUS: &str = "ambiguous shape: supply --dims name=value,...";

#[test]
fn one_vector() {
    let three = "expected 1 scalar arguments, got 3; the list has one item for each argument, so write one vector as [[1,2,3]]";
    let one = "argument 1: expected a JSON array for a dense axis; the list has one item for each argument, so write one vector as [[1,2,3]]";
    verify(
        "(a) : Vec Int n → Int",
        &["sum(a)", "if sum(a) > 1000 then 0 else sum(a)"],
        &[
            ("", "1 2 3", Ok("⟨result: 6⟩")),
            ("", "[[1,2,3]]", Ok("⟨result: 6⟩")),
            ("", " [ [1,\n2 ,3 ] ]\n", Ok("⟨result: 6⟩")),
            ("", "+1 -0 007", Ok("⟨result: 8⟩")),
            ("", "", Ok("⟨result: 0⟩")),
            ("", "[[]]", Ok("⟨result: 0⟩")),
            ("", "[1,2,3]", Err(three)),
            ("", "[2]", Err(one)),
            ("", "[]", Err("expected 1 scalar arguments, got 0")),
            ("", "[[1],[2]]", Err("expected 1 scalar arguments, got 2")),
            ("n=3", "1 2 3", Ok("⟨result: 6⟩")),
            ("n=3", "[[1,2,3]]", Ok("⟨result: 6⟩")),
            ("n=2", "1 2 3", Err("expected 2 elements, got 3")),
            (
                "n=2",
                "[[1,2,3]]",
                Err("Nat 'n' from --dims is 2, but argument 1 axis 0 has 3"),
            ),
            ("m=2", "1 2 3", Err("unknown dimension m")),
            ("n", "1 2 3", Err("expected --dims m=2,n=3")),
            ("n=x", "[[1]]", Err("invalid dimension n")),
            ("n=1,n=1", "[[1]]", Err("duplicate dimension n")),
        ],
    );
}

/// The total number of cells is right in lists that are split in the wrong
/// place, so the lengths of every list are compared.
#[test]
fn vectors_of_one_length() {
    verify(
        "(a, b) : Vec Real n × Vec Real n → Real",
        &[
            "sum(a) - sum(b)",
            "if sum(a) > 9.0 then 0.0 else sum(a) - sum(b)",
        ],
        &[
            ("", "1 2 3 .5", Ok("⟨result: -0.5⟩")),
            ("", "[[1,2],[3,0.5]]", Ok("⟨result: -0.5⟩")),
            ("", "", Ok("⟨result: 0⟩")),
            ("", "[[],[]]", Ok("⟨result: 0⟩")),
            (
                "",
                "[[1],[2,3,4]]",
                Err("Nat 'n' from argument 1 axis 0 is 1, but argument 2 axis 0 has 3"),
            ),
            (
                "",
                "1 2 3",
                Err("input length 3 cannot satisfy dimension n"),
            ),
            ("", "[[1,2]]", Err("expected 2 scalar arguments, got 1")),
            (
                "",
                "[[1,2],3]",
                Err("argument 2: expected a JSON array for a dense axis"),
            ),
            ("n=2", "1 2 3 4", Ok("⟨result: -4⟩")),
            ("n=1", "1 2 3 4", Err("expected 2 elements, got 4")),
        ],
    );
}

#[test]
fn vectors_of_two_lengths() {
    verify(
        "(a, b) : Vec Int n × Vec Int m → Int",
        &[
            "sum(a) - sum(b)",
            "if sum(a) > 9 then 0 else sum(a) - sum(b)",
        ],
        &[
            ("", "1 2 3 4 5", Err(AMBIGUOUS)),
            ("", "[[1,2],[3,4,5]]", Ok("⟨result: -9⟩")),
            ("n=2", "1 2 3 4 5", Ok("⟨result: -9⟩")),
            ("n=2,m=3", "1 2 3 4 5", Ok("⟨result: -9⟩")),
            ("n=2,m=2", "1 2 3 4 5", Err("expected 4 elements, got 5")),
        ],
    );
}

#[test]
fn a_vector_and_a_number() {
    verify(
        "(a, k) : Vec Int n × Int → Int",
        &["sum(a) - k", "if k > 9 then 0 else sum(a) - k"],
        &[
            ("", "1 2 3", Ok("⟨result: 0⟩")),
            ("", "[[1,2],3]", Ok("⟨result: 0⟩")),
            ("", "3", Ok("⟨result: -3⟩")),
            ("", "[[],3]", Ok("⟨result: -3⟩")),
            ("", "", Err("input length 0 cannot satisfy dimension n")),
            ("", "[1,2,3]", Err("expected 2 scalar arguments, got 3")),
            ("n=2", "[[1,2],3]", Ok("⟨result: 0⟩")),
            ("n=1", "1 2 3", Err("expected 2 elements, got 3")),
        ],
    );
}

#[test]
fn one_matrix() {
    let depth = "expected 1 scalar arguments, got 2; the list has one item for each argument, so write one matrix as [[[1,2],[3,4]]]";
    // The second body needs the scalar evaluator, and no sum, which native
    // builds cannot compute there yet (bn-1xv0o).
    verify(
        "(m) : Matrix Int a b → Matrix Int a b",
        &["m", "if length(m) > 9 then m else m"],
        &[
            ("", "[[[1,2],[3,4]]]", Ok("⟨result: [[1, 2], [3, 4]]⟩")),
            ("", "[[1,2],[3,4]]", Err(depth)),
            ("", "1 2 3 4", Err(AMBIGUOUS)),
            ("a=2", "1 2 3 4", Ok("⟨result: [[1, 2], [3, 4]]⟩")),
            ("b=1", "1 2", Ok("⟨result: [[1], [2]]⟩")),
            (
                "a=3",
                "1 2 3 4",
                Err("input length 4 cannot satisfy dimension b"),
            ),
            (
                "",
                "[[[1,2],[3]]]",
                Err("argument 1: array extent 1 does not match expected 2"),
            ),
            (
                "b=3",
                "[[[1,2],[3,4]]]",
                Err("Nat 'b' from --dims is 3, but argument 1 axis 1 has 2"),
            ),
        ],
    );
}

/// Only `--dims` can give a length behind an empty axis.
#[test]
fn an_empty_matrix() {
    verify(
        "(m) : Matrix Int a b → Int",
        &["sum(m)"],
        &[
            (
                "",
                "[[]]",
                Err("ambiguous empty shape: supply --dims b=..."),
            ),
            ("b=3", "[[]]", Ok("⟨result: 0⟩")),
            ("a=0,b=3", "", Ok("⟨result: 0⟩")),
        ],
    );
    verify(
        "(m) : Matrix Int a b → String",
        &["f\"{length(m)}\""],
        &[
            ("b=3", "[[]]", Ok("⟨result: \"0\"⟩")),
            ("a=0,b=3", "", Ok("⟨result: \"0\"⟩")),
            ("a=2,b=0", "", Ok("⟨result: \"2\"⟩")),
        ],
    );
}

/// The lengths of an argument follow from products only through their factors.
#[test]
fn a_product_of_lengths() {
    verify(
        "(m, v) : Matrix Int a b × Vec Int a*b → Vec Int a*b",
        &["v"],
        &[
            (
                "",
                "[[[1,2],[3,4]],[5,6,7,8]]",
                Ok("⟨result: [5, 6, 7, 8]⟩"),
            ),
            (
                "",
                "[[[1,2],[3,4]],[5,6,7]]",
                Err("argument 2 axis 0 has 3, which is not a*b"),
            ),
            ("a=2,b=1", "1 2 3 4", Ok("⟨result: [3, 4]⟩")),
        ],
    );
    verify(
        "(v, w) : Vec Int k*2 × Vec Int k*3 → Vec Int k*2",
        &["v"],
        &[
            ("", "[[1,2],[3,4,5]]", Ok("⟨result: [1, 2]⟩")),
            (
                "",
                "[[1,2,3],[4,5]]",
                Err("argument 1 axis 0 has 3, which is not 2*k"),
            ),
        ],
    );
}

#[test]
fn only_numbers() {
    verify(
        "(a, b) : Real × Bool → Real",
        &["if b then a else 0.0 - a"],
        &[
            ("", "1.5 false", Ok("⟨result: -1.5⟩")),
            ("", "[1.5, false]", Ok("⟨result: -1.5⟩")),
            ("", "[1.5]", Err("expected 2 scalar arguments, got 1")),
            (
                "",
                "[true, 1]",
                Err("argument 1: expected Real, got 'true'"),
            ),
            ("", "[1.5, false", Err("expected a JSON argument array")),
            (
                "",
                "[[1.5], false]",
                Err("argument 1: expected a number or Bool"),
            ),
        ],
    );
    verify(
        "() : () → Int",
        &["3"],
        &[
            ("", "", Ok("⟨result: 3⟩")),
            ("", "[]", Ok("⟨result: 3⟩")),
            ("", "[1]", Err("expected 0 scalar arguments, got 1")),
        ],
    );
}

/// Lengths from `--dims` can be too large to multiply or to add. Unchecked,
/// `n` twice would wrap to the length of an empty input.
#[test]
fn lengths_that_are_too_large() {
    const LIMIT: &str = "array exceeds element limit";
    const HALF: &str = "n=9223372036854775808";
    const MOST: &str = "n=18446744073709551615";
    let shown = "Nat 'n' from --dims is 9223372036854775808, but argument 1 axis 0 has 0";
    verify(
        "(a, b) : Vec Int n × Vec Int n → Int",
        &[
            "sum(a) - sum(b)",
            "if sum(a) > 100000 then 0 else sum(a) - sum(b)",
        ],
        &[
            (HALF, "", Err(LIMIT)),
            (HALF, "1 2", Err(LIMIT)),
            (HALF, "[[],[]]", Err(shown)),
            (MOST, "", Err(LIMIT)),
            (MOST, "1 2", Err(LIMIT)),
            ("n=16777217", "", Err(LIMIT)),
            ("n=16777216", "", Err("expected 33554432 elements, got 0")),
        ],
    );
    let half = "n=9223372036854775808,m=1";
    let third = "n=4611686018427387904,m=3";
    for (result, body) in [
        ("String", "f\"{length(a)} {length(b)}\""),
        ("Int", "sum(b)"),
    ] {
        verify(
            &format!("(a, b) : Matrix Int n m × Vec Int n → {result}"),
            &[body],
            &[
                (half, "", Err(LIMIT)),
                (half, "1 2", Err(LIMIT)),
                (third, "", Err(LIMIT)),
                (third, "1 2", Err(LIMIT)),
                ("n=9223372036854775808,m=2", "", Err(LIMIT)),
                ("n=9223372036854775808,m=0", "", Err(LIMIT)),
                ("n=0,m=9223372036854775808", "", Err(LIMIT)),
                ("m=9223372036854775808", "", Err(LIMIT)),
            ],
        );
    }
}

/// The sums are checked by themselves, whatever limits one argument.
#[test]
fn sums_of_lengths_do_not_wrap() {
    use tessera::vector_input::{LengthError, bind_lengths};
    let product = |axes: &[usize]| Ok::<usize, LengthError>(axes.iter().product());
    let half = "9223372036854775808";
    // Known cells, then the cells for each unit of an unknown length.
    let cases: [&[&[&str]]; 2] = [&[&[half], &[half]], &[&["n", half], &["n", half]]];
    for inputs in cases {
        let found = bind_lengths(inputs, 0, Default::default(), product);
        let why = found.expect_err("a refusal").to_string();
        assert_eq!(why, "array element count overflow", "{inputs:?}");
    }
}
