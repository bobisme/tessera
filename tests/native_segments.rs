//! `std.segmented` in packaged native programs (bn-3arxo). A test beside the
//! lowering covers offsets that the module never lets through.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};

const USE: &str = "use std.segmented as ragged\nuse std.collections as c\nuse std.seq (range)\n";

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

fn matches(stock: bool, cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, succeed)| {
        let program = Program {
            stock,
            ..packaged.program(name, &format!("{USE}{source}"))
        };
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

#[test]
fn offsets_and_failures() {
    matches(
        true,
        &[
            (
                "offsets",
                "main(o, xs) : Seq Int × Seq (Int, Int) → Result (Seq Int, Seq Int, Int) ragged.Error ←
  s ← ragged.fromFlat(o, xs)?
  Ok((ragged.reduce((t, x) ↦ t + x.0 × x.1, 1, s), ragged.values(ragged.scanAfter((t, x) ↦ t - x.1, 0, s)), ragged.count(s)))
",
                &[
                    "[[0,2,2,3],[[1,2],[3,4],[5,6]]]",
                    "[[0,0,3,3],[[1,2],[3,4],[5,6]]]",
                    "[[0],[]]",
                    "[[],[]]",
                    "[[1,3],[[1,2],[3,4],[5,6]]]",
                    "[[0,2],[[1,2],[3,4],[5,6]]]",
                    "[[0,4],[[1,2],[3,4],[5,6]]]",
                    "[[0,2,1,3],[[1,2],[3,4],[5,6]]]",
                    "[[-1,3],[[1,2],[3,4],[5,6]]]",
                    "[[0,1],[[9223372036854775807,2]]]",
                ],
                3,
            ),
            (
                "order",
                "main(xs) : Seq (Seq Int) → (Seq Int, Seq Int) ←
  s ← ragged.fromNested(xs)
  unused ← ragged.reduce((t, x) ↦ t + x, 9223372036854775800, s)
  scanned ← ragged.scanAfter((t, x) ↦ quotient(t, x), 100, s)
  (ragged.values(scanned), ragged.offsets(scanned))
",
                &["[[[1],[],[3,2]]]", "[[[1,0],[9]]]", "[[[9],[0]]]", "[[[],[]]]", "[[]]"],
                3,
            ),
        ],
    );
}

#[test]
fn states_of_every_storage() {
    matches(
        false,
        &[
            (
                "sized",
                "main(xs) : Seq (Seq I64) → (Seq I64, Seq (I64, Int), Seq I64) ←
  s ← ragged.fromNested(xs)
  one ← toI64(1)
  pairs ← ragged.reduce((t, x) ↦ (t.0 - x, t.1 + 1), (toI64(0), 0), s)
  (ragged.reduce((t, x) ↦ t × x, one, s), pairs, ragged.values(ragged.scanAfter((t, x) ↦ t + x, one, s)))
",
                &[
                    "[[[1,2],[],[5]]]",
                    "[[]]",
                    "[[[4611686018427387904,2]]]",
                    "[[[9223372036854775807]]]",
                ],
                2,
            ),
            (
                "records",
                "type S ← ⟨n: Int ∥ last: Option String ∥ all: Seq String⟩
start(all) : Seq String → S ← ⟨n: 0 ∥ last: None() ∥ all: all⟩
main(xs) : Seq (Seq String) → (Seq S, Seq Bool, Seq (Int, Int)) ←
  s ← ragged.fromNested(xs)
  flags ← ragged.scanAfter((t, x) ↦ t = (length(x) = 1), true, s)
  pairs ← ragged.reduce((t, x) ↦ (t.1 + 1, t.0 + length(x)), (0, 0), s)
  (ragged.reduce((t, x) ↦ ⟨n: t.n + 1 ∥ last: Some(f\"{x}{t.n}\") ∥ all: [..t.all, x]⟩, start([\"^\"]), s), ragged.values(flags), pairs)
",
                &[r#"[[["a","bc"],[],["é"]]]"#, "[[[],[]]]", "[[]]"],
                3,
            ),
            (
                "maps",
                "main(xs, k) : Seq (Seq String) × Int → (Seq (Map String Int), Option (Seq String), Seq Int) ←
  s ← ragged.fromNested(xs)
  seed ← c.mapFromEntries(map(i ↦ (f\"k{i}\", i), range(0, k)))
  (ragged.reduce((m, x) ↦ c.mapInsert(x, length(c.mapEntries(m)), m), seed, s), ragged.get(k, s), ragged.values(ragged.mapValues(length, s)))
",
                &[
                    r#"[[["a","k0","a"],[],["é"]],2]"#,
                    r#"[[["a"],[]],0]"#,
                    "[[],1]",
                ],
                3,
            ),
        ],
    );
}

/// The bodies are equal, so they become one function.
#[test]
fn segments_in_a_shared_body() {
    matches(
        false,
        &[("shared", "part(xs, k) : Seq (Seq String) × Int → (Seq String, Seq Int) ←
  y ← 1 × (k + 1) + 2 × (k + 2) + 3 × (k + 3) + 4 × (k + 4) + 5 × (k + 5) + 6 × (k + 6) + 7 × (k + 7) + 8 × (k + 8) + 9 × (k + 9) + 10 × (k + 10) + 11 × (k + 11) + 12 × (k + 12)
  s ← ragged.fromNested(xs)
  (ragged.reduce((t, x) ↦ f\"{t}{x}\", f\"{y}\", s), ragged.values(ragged.scanAfter((t, x) ↦ quotient(t, length(x)), y, s)))
main(a, b, k) : Seq (Seq String) × Seq (Seq String) × Int → ((Seq String, Seq Int), (Seq String, Seq Int), Seq (Seq String, Seq Int)) ← (part(a, k), part(b, k + 1), map(i ↦ part(a, i), [1, 2]))
", &["[[[\"a\",\"bc\"],[],[\"é\"]],[[\"x\"]],3]", "[[],[[]],0]", "[[[\"a\"]],[[\"b\",\"\"]],1]"], 2)],
    );
}

/// The seed of a segment comes from outside, or from a loop around it.
#[test]
fn segments_inside_other_loops() {
    matches(
        false,
        &[(
            "loops",
            "join(xs, seed) ← ragged.reduce((t, x) ↦ f\"{t}{x}\", seed, ragged.fromNested(xs))
main(xss, z) : Seq (Seq (Seq String)) × String → (Seq (Seq String), Seq String, Seq Int) ←
  seed ← f\"{z}{z}\"
  rows ← map(xs ↦ join(xs, seed), xss)
  folded ← fold((t, xs) ↦ join([t, ..xs], f\"{length(t)}\"), [seed], xss)
  inner ← ragged.reduce((n, xs) ↦ n + sum(map(length, join(xs, seed))), 0, ragged.fromNested([xss, xss]))
  (rows, folded, inner)
",
            &[
                r#"[[[["a","b"],[],["c"]],[],[["long enough to be on the heap"]]],"<"]"#,
                r#"[[],"é"]"#,
                r#"[[[],[[]]],""]"#,
            ],
            3,
        )],
    );
}
