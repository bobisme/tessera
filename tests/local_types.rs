//! Types on local values, lambda parameters and local functions (bn-zgbo8).
use std::{fs, path::Path, process::Command};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

fn with(source: &str, args: &[&str]) -> (bool, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    fs::write(&path, source).unwrap();
    let (ok, output) = tessera(dir.path(), args);
    (ok, output, fs::read_to_string(path).unwrap())
}

const PROGRAM: &str = "\
type Row ← Seq Int

f(x: Int) → Int ←
  y : Int ← x + 1
  small(j: Int, k: Int) → Bool ← j < k + y
  rows : Row ←
    more : Row ← [2]
    [1,..more]
  total ← rows → fold((t: Int, v: Int) ↦ t + v, 0)
  if small(total, 3) then y else y + total

test f
  1 ⇒ 2

test \"typed locals\"
  want : Int ← 2
  twice(n: Int) → Int ← 2 × n
  assert f(1) = want
  assert twice(want) = 4

main() → Int ← f(1)
";

#[test]
fn a_program_with_local_types_runs_and_passes_its_tests() {
    let (ok, output, _) = with(PROGRAM, &["run", "p.tes"]);
    assert!(ok && output.contains("⟨result: 2⟩"), "{output}");
    let (ok, output, _) = with(PROGRAM, &["test", "p.tes"]);
    assert!(ok && output.contains("2 passed"), "{output}");
}

#[test]
fn a_test_checks_the_types_in_its_body() {
    let source = "main() → Int ← 1\n\ntest \"wrong\"\n  want : String ← 5\n  assert main() = 1\n";
    let (ok, output, _) = with(source, &["test", "p.tes"]);
    let expected = "line 4: 'want' is declared String, but its value is Int";
    assert!(!ok && output.contains(expected), "{output}");
}

#[test]
fn the_formatter_keeps_and_spaces_local_types() {
    let (ok, output, same) = with(PROGRAM, &["fmt", "p.tes"]);
    assert!(ok, "{output}");
    assert_eq!(same, PROGRAM);
    let tight = PROGRAM
        .replace("  y : Int ← ", "  y:Int←")
        .replace("small(j: Int, k: Int) → Bool ←", "small(j:Int,k:Int)→Bool←")
        .replace("(t: Int, v: Int)", "(t:Int,v:Int)");
    let (ok, output, spaced) = with(&tight, &["fmt", "p.tes"]);
    assert!(ok, "{output}");
    assert_eq!(spaced, PROGRAM);
}

/// bn-ntqx2: the message named the tests of the file instead.
#[test]
fn the_formatter_names_a_type_it_cannot_read() {
    let source = "f(x: Int) → Int ←\n  y : ← x + 1\n  y\n\ntest f\n  1 ⇒ 2\n";
    let (ok, output, _) = with(source, &["fmt", "p.tes"]);
    let expected = "line 2:5: expected a type after 'y :'";
    assert!(!ok && output.contains(expected), "{output}");
}

#[test]
fn renames_follow_names_in_local_types_and_functions() {
    let (ok, output, text) = with(PROGRAM, &["rename", "p.tes", "5:9", "left"]);
    assert!(ok, "{output}");
    assert!(
        text.contains("  small(left: Int, k: Int) → Bool ← left < k + y\n"),
        "{text}"
    );
    let (ok, output, text) = with(PROGRAM, &["rename", "p.tes", "Row", "Line"]);
    assert!(ok, "{output}");
    assert_eq!(text, PROGRAM.replace("Row", "Line"));
}

/// Every refused form gives its own message and no others.
#[test]
fn a_refused_type_causes_no_other_error() {
    for (source, expected) in [
        (
            "main() → Int ←\n  free(j) ← j + 1\n  free(2)\n",
            "p.tes:2:3: a local function needs a type for each parameter and a result type, as in free(x: Int) → Int ← …; or bind a lambda: free ← j ↦ …",
        ),
        (
            "main() → Int ←\n  add ← (a: Int, b) ↦ a + b\n  add(1, 2)\n",
            "p.tes:2:20: give every parameter of the lambda a type, or none of them",
        ),
        (
            "f(x: Int) → Int ←\n  y : ← x\n  y\nmain() → Int ← f(1)\n",
            "p.tes:2:5: expected a type after 'y :'",
        ),
        (
            "type Row ← ⟨a: Int⟩\nmain() → Int ←\n  r : Row ← ⟨a: \"x\"⟩\n  r.a\n",
            "p.tes:line 3: 'r' is declared Row (⟨a: Int⟩), but its value is ⟨a: String⟩",
        ),
        (
            "f(xs: Vec Int n) → Int ←\n  ys : Vec F64 _ ← 2 × xs\n  sum(ys)\nmain() → Int ← f([1, 2])\n",
            "p.tes:line 2: 'ys' is declared Vec F64 _, but its value is Vec Int _",
        ),
        (
            "main() → Seq Int ←\n  map((x: Int) ↦\n    y : Int ← x + 1\n    g(z: Int) → Int ← z × y\n    g(2), [1, 2])\n",
            "the lambda on line 2 is inside brackets and must fit on that line",
        ),
        (
            "main() → Int ←\n  y : int ← 1\n  y\n",
            "p.tes:line 2: the type of 'y' uses 'int', which is not a type",
        ),
    ] {
        let (ok, output, _) = with(source, &["check", "p.tes", "--no-lean"]);
        assert!(!ok && output.contains(expected), "{source}\n{output}");
        let errors = output.lines().filter(|line| line.contains("p.tes:"));
        assert_eq!(errors.count(), 1, "{source}\n{output}");
    }
}

/// Independent errors are still reported beside a refused local function.
#[test]
fn other_errors_are_still_reported() {
    let source = "f(x: Int) → Int ←\n  g(a) ← a\n  g(x)\nmain() → Int ← f(1) + gone(2)\n";
    let (_, output, _) = with(source, &["check", "p.tes", "--no-lean"]);
    assert!(
        output.contains("p.tes:4:27: unknown name 'gone'"),
        "{output}"
    );
    assert!(!output.contains("unknown name 'g'"), "{output}");
}

/// The forms that authors wrote, in smaller programs.
#[test]
fn forms_that_authors_write() {
    for (source, expected) in [
        (
            "type State ← ⟨seen: Set Int ∥ order: Seq Int⟩\nmain(xs: Seq Int) → Seq Int ←\n  start : State ← ⟨seen: setFromItems([]) ∥ order: []⟩\n  step ← (s: State, x: Int) ↦\n    again : Bool ← containsKey(x, s.seen)\n    if again then s else ⟨seen: setInsert(x, s.seen) ∥ order: [..s.order, x]⟩\n  fold(step, start, xs).order\n",
            "⟨result: [3, 1]⟩",
        ),
        (
            "use std.seq as seq\n\nmain(xs: Seq Int) → Seq Int ←\n  if length(xs) = 0 then\n    none : Seq Int ← []\n    none\n  else\n    keep(p: (Int, Int)) → Bool ← p.0 < 2\n    map(((_, x): (Int, Int)) ↦ x, filter(keep, seq.enumerate(xs)))\n",
            "⟨result: [3, 1]⟩",
        ),
        (
            "main(xs: Seq Int) → Int ←\n  s : Map Int Int ← fold((m: Map Int Int, x: Int) ↦ mapInsert(x, x, m), mapFromEntries([]), xs)\n  length(mapEntries(s))\n",
            "⟨result: 2⟩",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("p.tes"), source).unwrap();
        fs::write(dir.path().join("input"), "[[3, 1, 3]]").unwrap();
        let output = Command::new("sh")
            .current_dir(dir.path())
            .args(["-c", "\"$0\" run p.tes - < input"])
            .arg(env!("CARGO_BIN_EXE_tessera"))
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(text.contains(expected), "{source}\n{text}");
    }
}

/// A correct type leaves an array program where it is.
#[test]
fn array_programs_keep_their_plan() {
    for (body, plain) in [
        (
            "f(x: Int) → Int ← x × 2\n  sum(map(f, xs))",
            "f ← x ↦ x × 2\n  sum(map(f, xs))",
        ),
        (
            "f ← ((a, b): (Int, Int)) ↦ a × b\n  sum(map(x ↦ f((x, 2)), xs))",
            "f ← ((a, b)) ↦ a × b\n  sum(map(x ↦ f((x, 2)), xs))",
        ),
        (
            "f(v: Vec Int _) → Vec Int _ ← map(x ↦ x + 1, v)\n  sum(f(xs))",
            "f ← v ↦ map(x ↦ x + 1, v)\n  sum(f(xs))",
        ),
        (
            "m : Seq Int ← map(x ↦ x × 2, xs)\n  sum(m)",
            "m ← map(x ↦ x × 2, xs)\n  sum(m)",
        ),
        (
            "f(x: Int) → Int ← x × 2\n  sum(map(x ↦ x × 2, xs))",
            "sum(map(x ↦ x × 2, xs))",
        ),
    ] {
        let plan = |body: &str| {
            let source = format!("main(xs: Vec Int n) → Int ←\n  {body}\n");
            let (ok, output, _) = with(&source, &["plan", "p.tes"]);
            assert!(ok, "{source}\n{output}");
            output
        };
        let expected = plan(plain);
        assert!(expected.contains("Vec Int n → Int"), "{expected}");
        assert_eq!(plan(body), expected, "{body}");
    }
}

#[test]
fn array_programs_refuse_a_wrong_type() {
    for (body, expected) in [
        (
            "f(x: Int) → String ← x × 2\n  sum(map(f, xs))",
            "p.tes:line 2: the result of 'f' is declared String, but it is Int",
        ),
        (
            "f(v: Vec Int _) → Vec String _ ← map(x ↦ x + 1, v)\n  sum(f(xs))",
            "p.tes:line 2: the result of 'f' is declared Vec String _, but it is Seq Int",
        ),
        (
            "f ← ((a, b): (Int, String)) ↦ a × b\n  sum(map(x ↦ f((x, 2)), xs))",
            "p.tes:line 2: '(a, b)' is declared (Int, String), but it gets (Int, Int)",
        ),
        (
            "f(x: Int) → String ← x\n  sum(map(x ↦ x × 2, xs))",
            "p.tes:line 2: the result of 'f' is declared String, but it is Int",
        ),
    ] {
        let source = format!("main(xs: Vec Int n) → Int ←\n  {body}\n");
        for args in [&["check", "p.tes", "--no-lean"][..], &["plan", "p.tes"]] {
            let (ok, output, _) = with(&source, args);
            assert!(!ok && output.contains(expected), "{source}\n{output}");
        }
    }
}

/// Unknown types are listed with unknown names, in source order.
#[test]
fn unknown_types_are_listed_with_unknown_names() {
    for (source, expected) in [
        (
            "main(n: Int) → Int ←\n  s : Nope ← n\n  s + gone(n)\n",
            &["2:7: unknown name 'Nope'", "3:7: unknown name 'gone'"][..],
        ),
        (
            "main(n: Int) → Int ←\n  s ← gone(n)\n  f(x: Nope) → Seq Nada ← x\n  s\n",
            &[
                "2:9: unknown name 'gone'",
                "3:8: unknown name 'Nope'",
                "3:22: unknown name 'Nada'",
            ],
        ),
        // bn-13umz
        (
            "type P ← ⟨a: Nope⟩\nf(p: P) → Nada ← 1\nmain(n: Int) → Int ← n\n",
            &["1:18: unknown name 'Nope'", "2:13: unknown name 'Nada'"],
        ),
    ] {
        let (ok, output, _) = with(source, &["check", "p.tes", "--no-lean"]);
        let lines = output.lines().filter_map(|line| line.split_once("p.tes:"));
        let found: Vec<_> = lines.map(|(_, error)| error).collect();
        assert!(!ok, "{source}");
        assert_eq!(found, expected, "{source}\n{output}");
    }
    let test = "main() → Int ← 1\n\ntest \"t\"\n  x : Nope ← 1\n  assert x = 1\n";
    let (ok, output, _) = with(test, &["test", "p.tes"]);
    assert!(
        !ok && output.contains("4:7: unknown name 'Nope'"),
        "{output}"
    );
}
