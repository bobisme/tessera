//! Row origins in packaged native programs, which carry no witness (bn-3arxo).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};
use std::{path::Path, process::Command};

const USE: &str = "use std.origin as origin\nuse std.table as table\nuse std.seq (concat, range)\nscoped(xs, body) ← origin.withRows(xs, rows ↦ body(rows))\n";

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

/// The programs reach no host, so they build without `--native-effects`.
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
fn pairs_of_every_storage() {
    matches(
        false,
        &[
            (
                "mixed",
                "main(a) : Seq (String, Int, Bool, F64) → (Seq ((String, Int, Bool, F64), Bool), Seq (Bool, Bool), Seq (Int, String), Seq (F64, Int)) ← origin.withRows(a, columns)
columns(x) ←
  b ← origin.project(r ↦ r.2, x)
  n ← origin.project(r ↦ r.1, x)
  (origin.zipAligned(x, b), origin.zipAligned(b, origin.project(r ↦ r.1 > 1, x)), origin.zipAligned(n, origin.project(r ↦ r.0, x)), origin.zipAligned(origin.project(r ↦ r.3, x), n))
",
                &[r#"[[["a",1,true,0.5],["é",2,false,-0.0]]]"#, "[[]]"],
                2,
            ),
            (
                "nested",
                "main(a, p) : Seq (Seq Int) × Seq (Int, Int) → (Seq (Seq Int, Int), Seq ((Int, Int), Int), Seq ((Int, Int), (Int, Int))) ←
  lengths ← origin.withRows(a, x ↦ origin.zipAligned(x, origin.project(v ↦ length(v), x)))
  sums ← origin.withRows(p, x ↦ origin.zipAligned(x, origin.project(q ↦ q.0 + q.1, x)))
  (lengths, sums, origin.withRows(p, x ↦ origin.zipAligned(x, x)))
",
                &[
                    "[[[1,2],[]],[[1,2],[3,4]]]",
                    "[[],[]]",
                    "[[],[[9223372036854775807,1]]]",
                ],
                2,
            ),
            (
                "arrays",
                "main(a, b) : Vec Int 3 × Vec F64 n → (Seq (Int, Int), Seq F64) ←
  (origin.withRows(a, x ↦ origin.zipAligned(x, origin.project(v ↦ v × v, x))), origin.withRows(b, x ↦ origin.values(origin.project(v ↦ v × 2, x))))
",
                &["[[1,2,3],[1,2.5]]", "[[1,2,3],[]]"],
                2,
            ),
        ],
    );
}

/// Branded values pass through variants, options, branches and loops.
#[test]
fn rows_inside_other_values() {
    matches(
        false,
        &[
            (
                "held",
                "pub opaque type Carrier[a] ← Carry(Type a, Int)
main(a, c) : Seq String × Bool → (Seq (String, String), Seq (String, String), Seq String) ← origin.withRows(a, x ↦ held(x, c))
held(x, c) ←
  marked ← origin.project(v ↦ f\"{v}!\", x)
  (pick(x, if c then Some(marked) else None()), open(Carry(marked, 2), x), origin.values(if c then x else marked))
pick(x, o) ←
  match o
    Some(y) → origin.zipAligned(x, y)
    None() → origin.zipAligned(x, x)
open(c, x) ←
  match c
    Carry(y, k) → origin.zipAligned(origin.project(v ↦ f\"{v}{k}\", y), x)
",
                &[r#"[["a","b"],true]"#, r#"[["a"],false]"#, "[[],true]"],
                3,
            ),
            (
                "loops",
                "main(xs, ys, n) : Seq String × Seq Int × Int → (Seq String, Seq Int, Seq Int) ←
  text ← table.withRows(xs, rows ↦ table.values(fold((state, x) ↦ table.project(y ↦ f\"{y}{x}\", state), rows, ys)))
  grown ← iterate(zs ↦ table.withRows(zs, r ↦ map(p ↦ p.0 + p.1, table.zipAligned(r, table.project(x ↦ x × 2, r)))), n, ys)
  (text, grown, map(y ↦ table.withRows([y, 2], r ↦ sum(map(p ↦ p.0 × p.1, table.zipAligned(r, r)))), ys))
",
                &[
                    r#"[["a","b"],[1,2],3]"#,
                    "[[],[],0]",
                    r#"[["a"],[4611686018427387904],1]"#,
                    "[[],[1],-1]",
                ],
                2,
            ),
        ],
    );
}

/// One helper opens each scope and takes a callback, nested in itself.
#[test]
fn scopes_inside_scopes() {
    matches(
        false,
        &[
            (
                "helper",
                "main(a, b) : Seq Int × Seq Int → (Seq (Int, Int), Seq (Int, Int)) ←
  scoped(a, x ↦ scoped(b, y ↦ (origin.zipAligned(x, origin.project(v ↦ v + 1, x)), origin.zipAligned(y, y))))
",
                &["[[1,2],[3]]", "[[],[3,4]]", "[[9223372036854775807],[1]]"],
                2,
            ),
            (
                "captured",
                "main(a, b) : Seq Int × Seq Int → Seq (Int, Int) ← origin.withRows(a, x ↦ late(b, k ↦ origin.zipAligned(x, origin.project(v ↦ v + k, x))))
late(b, f) ← concat(map(k ↦ f(k), b))
",
                &["[[1,2],[3,4]]", "[[],[3]]", "[[1],[]]"],
                3,
            ),
            (
                "selected",
                "main(a) : Seq Int → (Seq (Int, Int), Seq (Int, Int), Seq Int) ←
  origin.withRows(a, x ↦ origin.select(origin.mask(v ↦ v > 1, x), x, y ↦ (origin.zipAligned(x, x), origin.zipAligned(y, origin.project(v ↦ v × 2, y)), origin.values(y))))
",
                &["[[1,2,3]]", "[[2,3]]", "[[]]"],
                3,
            ),
        ],
    );
}

/// A scope gives its rows a second name. Sorting moves rows that nothing reads
/// again, so it has to see the reads of both names.
#[test]
fn rows_with_two_names_stay_in_place() {
    matches(
        false,
        &[
(
"names",
"make(xs) ← map(x ↦ f\"{x}.\", xs)\nmain(a, k) : Seq String × Int → (Seq String, Seq String, Seq String) ←
  xs ← make(a)
  ys ← origin.withRows(xs, r ↦ reverse(origin.values(r)))
  zs ← origin.withRows(xs, r ↦ go(reverse(xs), r, k))
  (ys, zs, xs)
go(ys, r, k) ← if k > 1 then ys else origin.values(r)
",
&["[[\"b\",\"a\",\"a text on the heap\"],1]", "[[\"b\",\"a\",\"a text on the heap\"],2]", "[[],1]"],
3,
),
(
"beside",
"main(a, k) : Seq (String, Int) × Int → (Seq (String, Int), Seq ((String, Int), Int), Seq (String, Int)) ← origin.withRows(map(p ↦ (f\"{p.0}.\", p.1), a), r ↦ go(r, if k > 0 then Some(r) else None()))
go(r, o) ←
  n ← origin.project(p ↦ 0 - p.1, r)
  ys ← sortBy(p ↦ p.1, origin.values(r))
  zs ← match o
    Some(q) → reverse(origin.values(q))
    None() → sortBy(p ↦ p.0, origin.values(r))
  (ys, origin.zipAligned(r, n), zs)
",
&["[[[\"b\",2],[\"a\",3],[\"cc\",1]],1]", "[[[\"b\",2],[\"a\",3],[\"cc\",1]],0]", "[[],0]"],
3,
),
(
"rounds",
"make(xs) ← map(x ↦ f\"{x}.\", xs)\nmain(a, k) : Seq String × Int → (Seq String, Seq (Seq String), Seq String) ←
  xs ← make(a)
  ys ← fold((s, i) ↦ origin.withRows(s, r ↦ reverse(origin.values(r))), xs, range(0, k))
  (ys, map(i ↦ origin.withRows(xs, r ↦ reverse(origin.values(r))), range(0, k)), xs)
",
&["[[\"b\",\"a\",\"a text on the heap\"],3]", "[[\"b\",\"a\"],0]", "[[],2]"],
3,
),
],
    );
}

/// The two bodies are equal, so they become one function.
#[test]
fn scopes_in_a_shared_body() {
    matches(
        false,
        &[("shared", "part(xs, k) : Seq Int × Int → Seq Int ←
  y ← 1 × (k + 1) + 2 × (k + 2) + 3 × (k + 3) + 4 × (k + 4) + 5 × (k + 5) + 6 × (k + 6) + 7 × (k + 7) + 8 × (k + 8) + 9 × (k + 9) + 10 × (k + 10) + 11 × (k + 11) + 12 × (k + 12)
  origin.withRows(xs, r ↦ origin.select(origin.mask(v ↦ quotient(6, v) < k, r), r, z ↦ map(p ↦ p.0 + p.1, origin.zipAligned(z, origin.project(v ↦ v × y, z)))))
main(a, b, k) : Seq Int × Seq Int × Int → (Seq Int, Seq Int, Seq (Seq Int)) ← (part(a, k), part(b, k + 1), map(i ↦ part(a, i), [1, 2]))
", &["[[1,2,3],[6,-1],4]", "[[],[2],1]", "[[1],[2,0],1]", "[[5,9223372036854775807],[],1]"], 2)],
    );
}

#[test]
fn failures_keep_their_order() {
    matches(
        true,
        &[
            (
                "order",
                "main(xs) : Seq Int → (Seq Int, Seq Int) ← table.withRows(xs, rows ↦ both(rows))
both(rows) ←
  a ← table.project(x ↦ quotient(10, x), rows)
  m ← table.mask(x ↦ quotient(20, x - 1) > 0, rows)
  unused ← table.zipAligned(rows, table.project(x ↦ quotient(7, x + 9), rows))
  (table.select(m, a, table.values), table.values(table.project(x ↦ x + 9223372036854775805, rows)))
",
                &["[[1,0]]", "[[0,1]]", "[[-9]]", "[[3]]", "[[2]]", "[[-5]]"],
                2,
            ),
            (
                "early",
                "check(x) : Int → Result Int String ← if x > 0 then Ok(x) else Err(\"bad\")
inner(rows, n) ←
  k ← check(n)?
  Ok(map(x ↦ x + k, table.values(rows)))
main(xs, n) : Seq Int × Int → Result (Seq Int) String ← table.withRows(xs, rows ↦ inner(rows, n))
",
                &["[[1,2],1]", "[[1,2],0]", "[[],5]"],
                2,
            ),
        ],
    );
}

/// A native program never compares witnesses, so the compiler has to refuse
/// each mix of two origins, in the words of `run`.
#[test]
fn mixed_origins_do_not_build() {
    let packaged = Packaged::new();
    let cases = [
        (
            "nested",
            "main(a, b) : Seq Int × Seq Int → Seq (Int, Int) ← scoped(a, x ↦ scoped(b, y ↦ origin.zipAligned(x, y)))\n",
        ),
        (
            "callback",
            "main(a, b) : Seq Int × Seq Int → Seq (Int, Int) ← origin.withRows(a, x ↦ late(b, k ↦ origin.zipAligned(x, k)))
late(b, f) ← concat(map(k ↦ origin.withRows([k], r ↦ f(r)), b))
",
        ),
        (
            "mask",
            "main(a, b) : Seq Int × Seq Int → Seq Int ← scoped(a, x ↦ scoped(b, y ↦ origin.select(origin.mask(v ↦ v > 1, x), y, origin.values)))\n",
        ),
        (
            "selection",
            "main(a, b) : Seq Int × Seq Int → Seq (Int, Int) ← origin.withRows(a, x ↦ origin.select(origin.mask(v ↦ true, x), x, y ↦ origin.zipAligned(x, y)))\n",
        ),
        (
            "branch",
            "main(a, b) : Seq Int × Seq Int → Seq (Int, Int) ← scoped(a, x ↦ scoped(b, y ↦ origin.zipAligned(if length(a) > 1 then x else y, x)))\n",
        ),
        (
            "state",
            "main(a, b) : Seq Int × Seq Int → Seq (Int, Int) ← origin.withRows(a, x ↦ fold((s, v) ↦ origin.withRows([v], y ↦ origin.zipAligned(y, x)), [(1, 1)], b))\n",
        ),
    ];
    for (name, source) in cases {
        let program = packaged.program(name, &format!("{USE}{source}"));
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        let run = packaged::call(
            run.arg("run").arg(&program.source).args(["-", "--json"]),
            "[[1,2],[3,4]]",
        );
        let refused = packaged::diagnostic(&run);
        let message = refused["message"].as_str().unwrap();
        let expected = ["origin mismatch", "if needs a common arm type"];
        assert!(
            expected.iter().any(|why| message.contains(why)),
            "{name}: {message}"
        );
        for backend in packaged::backends() {
            let (built, binary) = packaged.build(&program, backend);
            assert!(!built.status.success() && !binary.exists(), "{name}");
            assert_eq!(packaged::diagnostic(&built), refused, "{name} {backend}");
        }
    }
}

/// Scopes in a program with effects and in a task.
#[test]
fn scopes_beside_effects() {
    let packaged = Packaged::new();
    let source = "use std.task as task
use std.io (printOrFail)
show(rows) ← map(p ↦ printOrFail(f\"{p.0} {p.1}\"), table.zipAligned(rows, table.project(x ↦ quotient(6, x), rows)))
total(xs, unit) : Seq Int × Unit → Int ← table.withRows(xs, r ↦ sum(map(p ↦ p.0 × p.1, table.zipAligned(r, r))))
run(xs, unit) : Seq Int × Unit → Option Int ←
  a ← task.spawn(total(xs), [])
  task.join(a)
main(xs) : Seq Int → Unit ←
  shown ← table.withRows(xs, rows ↦ show(rows))
  n ← getOr(task.scope(run(xs)), 0)
  printOrFail(f\"{n}\")
";
    let program = Program {
        effects: true,
        stock: false,
        ..packaged.program("effects", &format!("{USE}{source}"))
    };
    let cases = ["[[1,2,3]]", "[[]]", "[[1,0,2]]"].map(|input| ("", input));
    let runs = packaged.compare(&program, &cases);
    let succeeded = runs.iter().filter(|run| run.status.success()).count();
    assert_eq!(succeeded, 2, "{runs:?}");
}

/// Origins of parameters stay refused, under the name that the author wrote.
#[test]
fn other_origins_are_refused_by_name() {
    let packaged = Packaged::new();
    let program = Program {
        source: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/scoped_origins/aligned.tes"),
        ..packaged.program("aligned", "")
    };
    for (effects, why) in [
        (false, "ordered host effects are not supported"),
        (true, "standalone native effects support"),
    ] {
        let program = Program {
            effects,
            source: program.source.clone(),
            ..packaged.program("aligned", "")
        };
        packaged.refuses(&program, ("", "[[],[]]"), ("withParameters", why));
    }
}
