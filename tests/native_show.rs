//! The text of any value in packaged native programs (bn-2fcf).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, call, each, limited, text};
use std::{fs, path::Path};

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

fn matches(stock: bool, cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, succeed)| {
        let program = Program {
            stock,
            ..packaged.program(name, source)
        };
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

/// A String or a Rune is written as it is, and quoted inside another value.
#[test]
fn scalars_and_sequences() {
    matches(
        false,
        &[
            (
                "scalars",
                "main(n, r, b, s) : Int × F64 × Bool × String → String ← f\"{n}{s} {(n, r, b, s)} {(r / 3, Some(r))}\"\n",
                &[
                    r#"[5,2.5,true,"é\"\n\\"]"#,
                    r#"[-9223372036854775808,-0.0,false,""]"#,
                    r#"[1,1e300,false,"\u0000\u2028🙂"]"#,
                    r#"[1,1e-7,true,"'"]"#,
                ],
                4,
            ),
            (
                "sequences",
                "blank() : () → Seq Int ← []\nmain(xs, bs, rs, f) : Seq Int × Seq Bool × Seq F64 × F32 → String ←\n  f\"{xs}{blank()}{[]} {bs} {(bs, [xs, xs])} {rs} {(f, [f, f])}\"\n",
                &[
                    "[[1,-2,3],[true,false],[0.1,-0.0,1e21],0.1]",
                    "[[],[],[],1e30]",
                ],
                2,
            ),
            (
                "texts",
                "main(s, xs) : String × Seq String → String ←\n  r ← toRunes(s)\n  b ← encodeUtf8(s)\n  f\"{s} {xs} {[xs, xs]} {r} {(length(r), Some(r))} {b} {(b, [b])}\"\n",
                &[r#"["é\"'\n\\",["a","","λ\""]]"#, r#"["",[]]"#],
                2,
            ),
            (
                "arrays",
                "main(v, m, r) : Vec Int 3 × Matrix Int n 2 × Matrix F64 2 2 → String ← f\"{v} {(v, 1)} {m} {(m, Some(m))} {r}\"\n",
                &[
                    "[[1,2,3],[[1,2],[3,4],[5,6]],[[1.5,2],[3,-0.0]]]",
                    "[[1,2,3],[],[[0,0],[0,0]]]",
                ],
                2,
            ),
        ],
    );
}

#[test]
fn records_options_and_variants() {
    matches(
        false,
        &[
            (
                "options",
                "main(n, xs) : Int × Seq Int → String ←
  a ← if n > 0 then Some(Some(n)) else if n = 0 then Some(None()) else None()
  b ← if length(xs) > 0 then Some(xs) else None()
  f\"{a} {b} {Some(b)} {⟨n: n ∥ xs: xs ∥ u: ()⟩} {()} {((), ())}\"
",
                &["[5,[1,2]]", "[0,[]]", "[-1,[3]]"],
                3,
            ),
            (
                "variants",
                "type E ← Bad(Int, String) | Worse
pub opaque type Hidden ← Hidden(Int)
pub opaque type Box[a] ← Box(Type a) | Nothing()
type Tree ← Leaf | Node(Seq Tree, Int)
main(n, raw) : Int × Bytes → String ←
  e ← if n > 0 then Bad(n, \"x\") else Worse()
  r ← if n > 0 then Ok([n]) else Err(\"no\")
  t ← Node([Leaf(), Node([], n), Node([Node([Leaf()], 7)], n)], n)
  f\"{e} {[e, Worse()]} {Hidden(n)} {(Hidden(n), e)} {[Box(n)]} {Box(\"s\")} {r} {[r]} {t} {decodeUtf8(raw)}\"
",
                &["[1,[97,255]]", "[0,[97]]"],
                2,
            ),
            (
                "maps",
                "use std.collections as c
main(xs) : Seq (String, Int) → String ←
  m ← c.mapFromEntries(xs)
  f\"{xs} {m} {(m, 1)} {c.setFromItems(map(x ↦ x.0, xs))} {Some(c.multimapFromEntries(xs))}\"
",
                &[r#"[[["b",1],["a",2],["b",3]]]"#, "[[]]"],
                2,
            ),
            (
                "keys",
                "use std.random (Key, derive)\ntype K ← K(Key)\nmain(k) : Key → String ← f\"{K(derive(k, 1))}\"\n",
                &[r#"[{"generator":"philox4x32-10/1","seed":7,"path":[]}]"#],
                1,
            ),
        ],
    );
}

/// The first failure is the one of `run`: values fail in order, before any
/// text is written.
#[test]
fn loops_and_failures() {
    matches(
        true,
        &[
            (
                "rows",
                "main(xs) : Seq (Int, String) → (Seq String, String) ←
  (map(x ↦ f\"<{x}|{Some(x.1)}>\", xs), fold((t, x) ↦ f\"{t}{x};\", \"\", xs))
",
                &[r#"[[[1,"a"],[2,"b"],[3,"a longer text"]]]"#, "[[]]"],
                2,
            ),
            (
                "fails",
                "main(xs, n) : Seq Int × Int → (Seq String, String) ←
  (map(x ↦ f\"{(x + 9223372036854775805, x)}\", xs), f\"{(xs[n], 1)} {(n + 9223372036854775807, 1)}\")
",
                &["[[1,2],0]", "[[1,2,3],0]", "[[1],5]", "[[1,2],1]"],
                1,
            ),
        ],
    );
}

/// The invocation knows the text of an I/O failure, also inside a value.
#[test]
fn io_failures_inside_values() {
    let packaged = Packaged::new();
    let source = "use std.fs as fs
use std.error (context)
type ReadError ← Read(IOError)
type ParseError ← Bad(Int)
type LoadError ← ErrorSet (ReadError, ParseError)
type Tree ← Leaf(Result String IOError) | Node(Seq Tree)
load(p) : String → Result String LoadError ← mapErr(e ↦ Read(e), fs.tryReadText(p))
main(p, stop) : String × Bool → Result String String ←
  r ← fs.tryReadText(p)
  shown ← f\"{r} {[r]} {(1, Some(r))} {Node([Leaf(r), Node([])])}\"
  if stop then Err(shown) else Ok(f\"{shown} {context(\"load\", load(p))}\")
";
    let program = Program {
        effects: true,
        ..packaged.program("failures", source)
    };
    let files = tempfile::tempdir().unwrap();
    fs::write(files.path().join("data"), "hello \"é\"\n").unwrap();
    let root = format!("--fs-root={}", files.path().display());
    let arguments = [root.as_str(), "--read=data", "--read=missing"];
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        for (path, held) in [("data", "Ok("), ("missing", "NotFound"), ("../x", "Err(")] {
            for stop in [false, true] {
                let input = format!("[{path:?},{stop}]");
                let mut run = limited(Path::new(env!("CARGO_BIN_EXE_tessera")));
                run.arg("run").arg(&program.source).arg("-").args(arguments);
                let expected = call(&mut run, &input);
                let shown = [text(&expected.stdout), text(&expected.stderr)].concat();
                assert!(shown.contains(held), "{input}: {expected:?}");
                let actual = call(limited(&binary).args(arguments), &input);
                assert_eq!(actual, expected, "{backend} {input}");
            }
        }
    }
}

/// Tasks have a small stack, and hand over the texts that they made. The tasks
/// run different helpers because of bn-1eq9b.
#[test]
fn texts_made_in_tasks() {
    let packaged = Packaged::new();
    let source = "use std.task as task
use std.seq (range)
use std.io (printOrFail)
type Tree ← Leaf | Node(Seq Tree)
row(n, unit) : Int × Unit → String ← f\"{⟨n: n ∥ xs: [n, n]⟩}\"
deep(n, unit) : Int × Unit → String ← f\"{fold((t, _) ↦ Node([t]), Leaf(), range(0, n))}\"
run(n, unit) : Int × Unit → String ←
  a ← task.spawn(row(n), [])
  b ← task.spawn(deep(n), [])
  y ← task.join(b)
  x ← task.join(a)
  f\"{(x, y)}\"
main(n) : Int → Unit ← printOrFail(task.scope(run(n)))
";
    let program = Program {
        effects: true,
        stock: false,
        ..packaged.program("tasks", source)
    };
    let runs = packaged.compare(&program, &[("", "[1]"), ("", "[300]")]);
    assert!(runs.iter().all(|run| run.status.success()), "{runs:?}");
}

/// A path has no text of its own, and is refused while building.
#[test]
fn paths_are_refused() {
    let packaged = Packaged::new();
    let source = "use std.path as path\ntype P ← P(Path)\nmain(p) : String → String ← f\"{P(path.fromText(p))}\"\n";
    let expected = ("interpolation", "the runtime cannot write the text of P");
    let program = Program {
        effects: true,
        ..packaged.program("path", source)
    };
    packaged.refuses(&program, ("", r#"["a"]"#), expected);
}
