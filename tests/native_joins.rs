//! `join` and `leftJoin` in packaged native programs (bn-3arxo).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};
use std::process::Command;

const USE: &str = "use std.table as table
inner(a, b) ← table.withRows(a, l ↦ table.withRows(b, r ↦ table.innerJoin(l, r, m ↦ table.values(m))))
outer(a, b) ← table.withRows(a, l ↦ table.withRows(b, r ↦ table.leftJoin(l, r, m ↦ table.values(m))))
";

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

fn matches(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, succeed)| {
        let program = packaged.program(name, &format!("{USE}{source}"));
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

/// Pairs of Int are spans, and other rows are blocks, on either side.
#[test]
fn both_sides_have_every_storage() {
    matches(&[
        (
            "spans",
            "main(a, b, c) : Seq (Int, Int) × Seq (Int, Int) × Seq (Int, String) → (Seq (Int, Int, Int), Seq (Int, Int, Option Int), Seq (Int, Int, String), Seq (Int, String, Option Int), Seq (Int, String, Option String)) ←
  (inner(a, b), outer(a, b), inner(a, c), outer(c, b), outer(c, c))
",
            &[
                r#"[[[1,10],[2,20],[1,11]],[[1,5],[3,6],[1,7],[2,8]],[[2,"b"],[1,"a"],[9,""],[1,"é"]]]"#,
                "[[],[],[]]",
                r#"[[[1,2]],[],[[1,"x"]]]"#,
                r#"[[],[[1,2]],[[1,"x"],[-9223372036854775808,"y"]]]"#,
            ],
            4,
        ),
        (
            "keys",
            "main(a, b) : Seq (String, Int) × Seq (String, F64) → (Seq (String, Int, F64), Seq (String, Int, Option F64), Seq (Rune, Int, Option Int)) ←
  start ← p ↦ if length(p.0) = 0 then '\u{1f980}' else toRunes(p.0)[0]
  runes ← map(p ↦ (start(p), p.1), a)
  (inner(a, b), outer(a, b), outer(runes, runes))
",
            &[
                r#"[[["a",1],["",2],["a longer key on the heap",3],["a",4]],[["",-0.0],["a",0.0],["a longer key on the heap",1.5],["a",-0.0]]]"#,
                r#"[[["é",1]],[]]"#,
            ],
            2,
        ),
    ]);
}

/// I64 and U8 are keys and values wherever Int is, and a key with bounds joins an Int.
#[test]
fn sized_and_bounded_integers_join() {
    matches(&[
        (
            "sized",
            "main(a, b, n) : Seq (I64, I64) × Seq (I64, String) × I64 → (Seq (I64, I64, Option String), Seq (I64, String, I64), Seq (I64, I64, Option I64), I64) ←
  (outer(a, b), inner(b, a), outer(a, map(p ↦ (p.0 + n, p.1), a)), sum(map(p ↦ p.1 + p.2, inner(a, a))))
",
            &[
                r#"[[[1,10],[2,20],[1,11]],[[2,"b"],[1,"a"],[9223372036854775807,""]],1]"#,
                "[[],[],0]",
                r#"[[[9223372036854775807,1]],[],1]"#,
            ],
            2,
        ),
        (
            "bounded",
            "main(a, b) : Seq (Int[0..255], String) × Seq (Int, Int) → (Seq (Int, String, Int), Seq (Int, Int, Option String), Seq (Int[0..255], String, String)) ←
  (inner(a, b), outer(b, a), inner(a, a))
",
            &[
                r#"[[[1,"x"],[255,"y"]],[[255,3],[-1,4],[1,5]]]"#,
                "[[],[[1,2]]]",
            ],
            2,
        ),
        (
            "small",
            "main(a, b) : Seq (U8, String) × Seq (U8, U8) → (Seq (U8, String, U8), Seq (U8, U8, Option String)) ←
  (inner(a, b), outer(b, a))
",
            &[
                r#"[[[1,"x"],[255,"y"],[0,"z"]],[[255,3],[1,255],[7,0],[1,5]]]"#,
                "[[],[[1,2]]]",
            ],
            2,
        ),
    ]);
}

/// Values that own storage are copied for every row that they are in.
#[test]
fn values_of_every_kind_are_carried() {
    matches(&[(
        "values",
        "type Color ← Red | Tone(Int) | Named(String)
main(a, n) : Seq (Int, String) × Int → (Seq (Int, Color, Option (Seq String)), Seq (Int, Seq (Seq String), Option (Option Color)), Seq (Int, String, Option (Map String Int)), Int) ←
  colors ← map(p ↦ (p.0, color(p)), a)
  lists ← map(p ↦ (p.0 - 1, list(p.1)), a)
  nested ← map(p ↦ (p.0, [list(p.1), list(\"\")]), a)
  chosen ← map(p ↦ (p.0 + 1, if p.0 > 1 then Some(color(p)) else None()), a)
  tables ← map(p ↦ (p.0 × 2, frequencies(list(p.1))), a)
  (outer(colors, lists), outer(nested, chosen), outer(a, tables), quotient(6, n))
color(p) : (Int, String) → Color ← if p.0 = 1 then Red else if p.0 = 2 then Tone(length(p.1)) else Named(p.1)
list(s) : String → Seq String ← if length(s) = 0 then [] else [s, f\"{s} is on the heap, since it is long\"]
",
        &[
            r#"[[[1,"a"],[2,"b"],[3,"c"],[2,""],[4,"dd"]],3]"#,
            r#"[[[1,""]],1]"#,
            r#"[[[1,"a"],[2,"b"]],0]"#,
            "[[],1]",
        ],
        3,
    )]);
}

/// A repeated helper with a join, and a join of rows that were joined.
#[test]
fn joins_in_shared_bodies_and_of_joined_rows() {
    matches(&[(
        "again",
        "main(a, b) : Seq (Int, String) × Seq (Int, String) → (Seq String, Seq String, Seq String, Int) ←
  same ← table.withRows(a, l ↦ table.leftJoin(l, l, m ↦ table.innerJoin(table.project(p ↦ (p.0, getOr(p.2, \"\")), m), l, z ↦ length(table.values(z)))))
  (told(a, b), told(b, a), told(a, a), same)
told(a, b) : Seq (Int, String) × Seq (Int, String) → Seq String ←
  kept ← outer(a, b)
  others ← filter(p ↦ p.0 ≠ 2, kept)
  texts ← map(p ↦ f\"{p.0}: {p.1} {getOr(p.2, \"none\")}\", others)
  counts ← map(p ↦ f\"{p.0} {length(p.1)}\", inner(a, b))
  reverse([..texts, ..counts, f\"{length(kept)}\"])
",
        &[
            r#"[[[1,"a"],[2,"b"],[1,"c"]],[[1,"x"],[1,"y"],[3,"z"]]]"#,
            r#"[[],[[1,"x"]]]"#,
        ],
        2,
    )]);
}

/// The result would not fit in the address space, so no machine can make it.
/// `run` would fill its memory first.
#[test]
fn too_many_rows_are_a_resource_limit() {
    let packaged = Packaged::new();
    let source = "main(n) : Int → Int ←
  wide ← map(i ↦ (0, (i, i, i, i, i, i, i, i, i)), seq.range(0, n))
  length(inner(wide, wide))
";
    let source = format!("use std.seq as seq\n{USE}{source}");
    for backend in ["cranelift", "llvm"] {
        let (built, binary) = packaged.build(&packaged.program("many", &source), backend);
        assert!(built.status.success(), "{built:?}");
        let run = |input: &str| packaged::call(&mut packaged::limited(&binary), input);
        assert_eq!(run("30").stdout, "⟨result: 900⟩\n".as_bytes());
        let refused = run("1000000");
        assert!(!refused.status.success());
        let message = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert!(message.contains("cannot allocate joined rows"), "{message}");
    }
}

/// The type checker decides which keys go together, for `run` and for builds.
#[test]
fn sized_and_other_integers_do_not_join() {
    let packaged = Packaged::new();
    for (name, left, right) in [
        ("sized", "I64", "Int"),
        ("small", "U8", "I64"),
        ("whole", "U8", "Int"),
    ] {
        let source = format!(
            "{USE}main(a, b) : Seq ({left}, Int) × Seq ({right}, Int) → Seq (I64, Int, Int) ← inner(a, b)\n"
        );
        let expected = format!("join expects the same key type, got {left} and {right}");
        let program = packaged.program(name, &source);
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        let run = packaged::call(run.arg("run").arg(&program.source).arg("-"), "[[],[]]");
        assert!(!run.status.success());
        assert!(packaged::text(&run.stderr).contains(&expected), "{run:?}");
        for backend in packaged::backends() {
            let (built, binary) = packaged.build(&program, backend);
            assert!(!built.status.success() && !binary.exists());
            assert!(
                packaged::text(&built.stderr).contains(&expected),
                "{built:?}"
            );
        }
    }
}

/// `run` refuses F64 keys too. The others are what native tables refuse.
#[test]
fn other_keys_are_refused_by_name() {
    let packaged = Packaged::new();
    for (name, key, why) in [
        ("floats", "F64", None),
        (
            "flags",
            "Bool",
            Some("native joins need Int, Rune or String keys"),
        ),
        (
            "pairs",
            "(Int, Int)",
            Some("native joins need Int, Rune or String keys"),
        ),
    ] {
        let source =
            format!("{USE}main(a) : Seq ({key}, Int) → Seq ({key}, Int, Int) ← inner(a, a)\n");
        let program: Program = packaged.program(name, &source);
        let (built, binary) = packaged.build(&program, "cranelift");
        assert!(!built.status.success() && !binary.exists());
        let message = String::from_utf8_lossy(&built.stderr).into_owned();
        match why {
            Some(why) => assert!(
                message.contains(why) && message.contains("'join'"),
                "{message}"
            ),
            None => assert!(message.contains("hashable"), "{message}"),
        }
    }
}
