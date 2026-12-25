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
