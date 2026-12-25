//! Entries whose inputs are only arrays, or arrays and numbers, and whose
//! bodies need something that the array evaluators lack. `run`, stock Rust and
//! packaged Cranelift and LLVM builds must agree on them (bn-349w3).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, diagnostic, each, text};

/// A name, a program, and per input its printed result or part of its failure.
type Case = (
    &'static str,
    &'static str,
    &'static [(&'static str, Result<&'static str, &'static str>)],
);

fn verify(programs: &[Case]) {
    let packaged = Packaged::new();
    each(programs, |&(name, source, cases)| {
        let mut program = packaged.program(name, source);
        program.effects = source.contains("printOrFail");
        let inputs: Vec<_> = cases.iter().map(|&(input, _)| ("", input)).collect();
        for (&(input, expected), run) in cases.iter().zip(packaged.compare(&program, &inputs)) {
            let context = format!("{name} {input}: {run:?}");
            assert_eq!(run.status.success(), expected.is_ok(), "{context}");
            match expected {
                Ok(printed) => assert_eq!(text(&run.stdout).trim_end(), printed, "{context}"),
                Err(part) => {
                    let message = diagnostic(&run)["message"].as_str().unwrap().to_owned();
                    assert!(message.contains(part), "{context}");
                }
            }
        }
    });
}

#[test]
fn text_results_match() {
    verify(&[
        (
            "interpolated",
            "main(a) : Vec Int n → String ← f\"{sum(a)}\"\n",
            &[
                ("[[1,2,3]]", Ok("⟨result: \"6\"⟩")),
                ("1 2 3", Ok("⟨result: \"6\"⟩")),
                ("[[]]", Ok("⟨result: \"0\"⟩")),
                ("[[9223372036854775807,1]]", Err("overflow")),
            ],
        ),
        (
            "tuple",
            "main(a) : Vec Int n → (Int, String) ← (sum(a), \"x\")\n",
            &[("[[1,2,3]]", Ok("⟨result: (6, \"x\")⟩"))],
        ),
        (
            "record",
            "main(a) : Vec Int n → ⟨total: Int ∥ label: String⟩ ← ⟨total: sum(a) ∥ label: \"x\"⟩\n",
            &[("[[1,2,3]]", Ok("⟨total: 6, label: \"x\"⟩"))],
        ),
        (
            "with-a-number",
            "main(a, k) : Vec Int n × Int → String ← f\"{sum(a) + k}\"\n",
            &[("[[1,2,3],4]", Ok("⟨result: \"10\"⟩"))],
        ),
        (
            "rows",
            "use std.array as arr\nmain(m) : Matrix Int a b → String ← f\"{length(m)} {arr.length(m)}\"\n",
            &[
                ("[[[1,2],[3,4],[5,6]]]", Ok("⟨result: \"3 3\"⟩")),
                ("[[]]", Err("cannot infer Nat 'b' from empty input axes")),
            ],
        ),
        (
            "printed",
            "use std.io (printOrFail)\nmain(a) : Vec Int n → Int ←\n  printOrFail(\"x\")\n  sum(a)\n",
            &[("[[1,2,3]]", Ok("x\n⟨result: 6⟩"))],
        ),
    ]);
}

#[test]
fn numbers_and_conditions_match() {
    verify(&[
        (
            "compared",
            "main(a) : Vec Int n → Bool ← sum(a) > 3\n",
            &[
                ("[[1,2,3]]", Ok("⟨result: true⟩")),
                ("1 2", Ok("⟨result: false⟩")),
                ("[[]]", Ok("⟨result: false⟩")),
            ],
        ),
        (
            "compared-real",
            "main(a) : Vec F64 n → Bool ← sum(a) > 3.0\n",
            &[
                ("[[1.5,2]]", Ok("⟨result: true⟩")),
                ("1.5 1", Ok("⟨result: false⟩")),
            ],
        ),
        (
            "option",
            "main(a) : Vec Int n → Option Int ← if length(a) > 0 then Some(a[0]) else None()\n",
            &[
                ("[[7,8]]", Ok("⟨result: Some(7)⟩")),
                ("[[]]", Ok("⟨result: None⟩")),
            ],
        ),
        (
            "block",
            "main(a) : Vec Int n → Int ←\n  t ← sum(a)\n  t + 1\n",
            &[
                ("[[1,2,3]]", Ok("⟨result: 7⟩")),
                ("[[]]", Ok("⟨result: 1⟩")),
            ],
        ),
        // This was refused with "declare the input as a Seq".
        (
            "item",
            "main(xs) : Vec Int n → Int ← xs[1]\n",
            &[
                ("1 2", Ok("⟨result: 2⟩")),
                ("[[1]]", Err("index 1 is out of bounds")),
            ],
        ),
        (
            "item-real",
            "main(xs) : Vec F64 n → F64 ← xs[1]\n",
            &[
                ("1 2.5", Ok("⟨result: 2.5⟩")),
                ("[[1]]", Err("index 1 is out of bounds")),
            ],
        ),
    ]);
}

#[test]
fn sequences_and_shared_extents_match() {
    verify(&[
        (
            "sequence",
            "main(a) : Vec Int n → Seq Int ← map(x ↦ x + 1, a)\n",
            &[
                ("[[1,2]]", Ok("⟨result: [2, 3]⟩")),
                ("[[]]", Ok("⟨result: []⟩")),
            ],
        ),
        (
            "scaled",
            "main(a) : Vec Int n → Vec Int n ← a * 2\n",
            &[
                ("[[1,2]]", Ok("⟨result: [2, 4]⟩")),
                (
                    "[[1,9223372036854775807]]",
                    Err("integer overflow at logical index 1"),
                ),
            ],
        ),
        // The array evaluators check a shared name too.
        (
            "shared",
            "main(a, b) : Vec Int n × Vec Int n → String ← f\"{sum(a) + sum(b)}\"\n",
            &[
                ("[[1,2],[3,4]]", Ok("⟨result: \"10\"⟩")),
                (
                    "[[1,2],[3]]",
                    Err("Nat 'n' from argument 1 axis 0 is 2, but argument 2 axis 0 has 1"),
                ),
            ],
        ),
        (
            "helper",
            "count(s) : String → Int ← length(s)\nmain(a) : Vec Int n → Int ← sum(a) + count(\"ab\")\n",
            &[("[[1,2]]", Ok("⟨result: 5⟩"))],
        ),
    ]);
}

/// `toF32` of an F64 rounds to the nearest F32, ties to even, and fails beyond
/// the largest one. `toF64` of an F32 is exact.
#[test]
fn float_conversions_match() {
    const BEYOND: Result<&str, &str> = Err("non-finite F32 value");
    verify(&[
        (
            "narrow",
            "main(x) : F64 → F32 ← toF32(x)\n",
            &[
                ("[0.1]", Ok("⟨result: 0.1⟩")),
                ("[-0.0]", Ok("⟨result: -0⟩")),
                ("[-1e-46]", Ok("⟨result: -0⟩")),
                ("[16777217]", Ok("⟨result: 16777216⟩")),
                ("[16777219]", Ok("⟨result: 16777220⟩")),
                (
                    "[1.401298464324817e-45]",
                    Ok("⟨result: 0.000000000000000000000000000000000000000000001⟩"),
                ),
                (
                    "[3.4028235677973362e38]",
                    Ok("⟨result: 340282350000000000000000000000000000000⟩"),
                ),
                ("[3.4028235677973366e38]", BEYOND),
                ("[-1e39]", BEYOND),
            ],
        ),
        (
            "widen",
            "main(x) : F32 → F64 ← toF64(x)\n",
            &[
                ("[0.1]", Ok("⟨result: 0.10000000149011612⟩")),
                ("[-0.0]", Ok("⟨result: -0⟩")),
            ],
        ),
        (
            "each",
            "main(xs) : Seq F64 → Seq F32 ← map(x ↦ toF32(x), xs)\n",
            &[
                (
                    "[[0.1,16777217,-1e-50]]",
                    Ok("⟨result: [0.1, 16777216, -0]⟩"),
                ),
                ("[[]]", Ok("⟨result: []⟩")),
                ("[[1,2,3,4,5,6,7,8,1e39]]", BEYOND),
            ],
        ),
        (
            // A step that the program does not take cannot fail.
            "guarded",
            "main(x, y) : F64 × F32 → F32 ← if x > 1e30 then y else toF32(x * 2) + y\n",
            &[
                ("[1e39,2]", Ok("⟨result: 2⟩")),
                ("[1.5,2]", Ok("⟨result: 5⟩")),
            ],
        ),
        (
            "narrow-sum",
            "main(xs) : Vec F64 n → F32 ← toF32(sum(xs))\n",
            &[("[[0.1,2]]", Ok("⟨result: 2.1⟩")), ("[[1e39,0]]", BEYOND)],
        ),
        (
            "widen-sum",
            "main(xs) : Vec F32 n → F64 ← toF64(sum(xs))\n",
            &[("[[0.1,0]]", Ok("⟨result: 0.10000000149011612⟩"))],
        ),
        (
            "folded",
            "main(xs) : Seq F64 → F32 ← fold((s, x) ↦ s + toF32(x), toF32(0), xs)\n",
            &[
                ("[[0.1,0.2,0.3]]", Ok("⟨result: 0.6⟩")),
                ("[[1,1e39]]", BEYOND),
                ("[[3e38,3e38]]", BEYOND),
            ],
        ),
    ]);
}

/// A program that leaves the array evaluators, with items that are converted.
#[test]
fn int_and_real_vectors_combine() {
    let packaged = Packaged::new();
    let source = "main(a, b) : Vec Int n × Vec F64 n → Bool ← sum(a + b) > 1.0\n";
    let program = packaged.program("mixed", source);
    packaged.compare(&program, &[("", "[[1,2],[3,4]]"), ("", "[[1],[-1]]")]);
    // `run` rounds an Int above 2^53 and warns. Stock words the warning
    // differently.
    let program = Program {
        stock: false,
        ..packaged.program("mixed-large", source)
    };
    let large = "[[9007199254740993,-9007199254740995],[1,2]]";
    let found = packaged.compare(&program, &[("", large)]);
    assert!(text(&found[0].stderr).contains("Int 9007199254740993 may lose precision"));
}

/// Records and tuples inside the result, at any depth and with any value more
/// than once. The array launcher prints the text around each value.
#[test]
fn nested_results_match() {
    verify(&[
        (
            "pair",
            "main(xs) : Vec Int n → (Int, Int) ← (sum xs, length xs)\n",
            &[
                ("[[1,2,3]]", Ok("⟨result: (6, 3)⟩")),
                ("[[]]", Ok("⟨result: (0, 0)⟩")),
                ("[[9223372036854775807,1]]", Err("overflow")),
            ],
        ),
        (
            "one-member",
            "main(xs) : Vec Int n → (Int,) ← (sum xs,)\n",
            &[("[[1,2,3]]", Ok("⟨result: (6,)⟩"))],
        ),
        (
            "one-value",
            "main(xs) : Vec Int n → ⟨a: ⟨b: Int⟩⟩ ← ⟨a: ⟨b: sum xs⟩⟩\n",
            &[("[[1,2,3]]", Ok("⟨a: ⟨b: 6⟩⟩"))],
        ),
        (
            // The example in TYPES.md.
            "stats",
            "type Stats ← ⟨total: Int ∥ count: Int⟩
main(xs) : Vec Int n → (Stats, Int) ←
  stats ← ⟨total: sum xs ∥ count: length xs⟩
  ⟨total: total ∥ count: _⟩ ← stats
  (_, count) ← (total, stats.count)
  (stats, count)\n",
            &[("[[4,5]]", Ok("⟨result: (⟨total: 9 ∥ count: 2⟩, 2)⟩"))],
        ),
        (
            // Fields of the record are separated by a comma, inner ones by a bar.
            "arrays",
            "main(xs) : Vec Int n → ⟨a: (Vec Int n, (Int, Vec Int n)) ∥ b: Int ∥ c: ⟨d: Vec Int n⟩⟩ ←
  ys ← xs * xs
  ⟨a: (ys, (sum ys, xs)) ∥ b: length xs ∥ c: ⟨d: ys⟩⟩\n",
            &[
                (
                    "[[3,-2]]",
                    Ok("⟨a: ([9, 4], (13, [3, -2])), b: 2, c: ⟨d: [9, 4]⟩⟩"),
                ),
                ("[[]]", Ok("⟨a: ([], (0, [])), b: 0, c: ⟨d: []⟩⟩")),
                ("[[3037000500]]", Err("overflow")),
            ],
        ),
        (
            "reals",
            "main(xs) : Vec F64 n → ((F64, Vec F64 n), F64) ← ((sum xs, xs), sum (xs + xs))\n",
            &[
                ("[[1.5,-0.0,0.1]]", Ok("⟨result: ((1.6, [1.5, -0, 0.1]), 3.2)⟩")),
                ("[[2,1]]", Ok("⟨result: ((3, [2, 1]), 6)⟩")),
                ("[[1e308,1e308]]", Err("sum overflow at logical index 1")),
            ],
        ),
        (
            "tables",
            "main(xs) ← ⟨t: (frequencies xs, xs → positive)⟩\n",
            &[
                ("[[2,-1,2]]", Ok("⟨t: ([(2, 2), (-1, 1)], [2, 2])⟩")),
                ("[[]]", Ok("⟨t: ([], [])⟩")),
            ],
        ),
        (
            "two-inputs",
            "main(a, b) : Vec Int n × Vec Int m → ⟨p: ⟨q: Vec Int n⟩ ∥ r: (Vec Int m, Vec Int n)⟩ ← ⟨p: ⟨q: a⟩ ∥ r: (b, a)⟩\n",
            &[
                ("[[1,2],[3]]", Ok("⟨p: ⟨q: [1, 2]⟩, r: ([3], [1, 2])⟩")),
                ("[[],[3]]", Ok("⟨p: ⟨q: []⟩, r: ([3], [])⟩")),
            ],
        ),
        (
            "matrices",
            "main(x) : Matrix F32 m n → (Matrix F32 n m, ⟨s: F32 ∥ row: Vec F32 m⟩) ← (x → swapAxes 0 1, ⟨s: sum x ∥ row: x → sumAxis 1⟩)\n",
            &[(
                "[[[1,2],[3,4.5]]]",
                Ok("⟨result: ([[1, 3], [2, 4.5]], ⟨s: 10.5 ∥ row: [3, 7.5]⟩)⟩"),
            )],
        ),
    ]);
}

/// Fused loops keep every value that a nested result names, and a promise
/// about one of them is checked before anything is printed.
#[test]
fn nested_results_match_with_fusion() {
    let packaged = Packaged::new();
    let source = "main(a) : Vec Int n → ((Vec Int n, Int), Vec Int n)
  spec
    requires a distinct
  ←
    b ← (a + a) * a
    ((b, sum (b + a)), b + a)\n";
    let mut program = packaged.program("fused", source);
    program.fusion = true;
    let cases = [
        ("", "[[1,2,3]]"),
        ("", "[[]]"),
        ("", "[[1,1]]"),
        ("", "[[4611686018427387904]]"),
    ];
    let runs = packaged.compare(&program, &cases);
    let good: Vec<_> = runs.iter().map(|run| run.status.success()).collect();
    assert_eq!(good, [true, true, false, false]);
    assert_eq!(
        text(&runs[0].stdout),
        "⟨result: (([2, 8, 18], 34), [3, 10, 21])⟩\n"
    );
}
