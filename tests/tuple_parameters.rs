//! A parameter of a named function can take a tuple apart, as in
//! `dist((x, y)) ← …` (bn-2yb3d).
use std::{fs, path::Path, process::Command};
use tessera::language::Language;

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[path = "support/packaged.rs"]
mod packaged;

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    // Diagnostics give the whole path.
    let text = text.replace(&format!("{}/", dir.display()), "");
    (output.status.success(), text)
}

fn on(args: &[&str], source: &str, input: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), input).unwrap();
    tessera(dir.path(), args)
}

fn run(source: &str, input: &str) -> (bool, String) {
    on(&["run", "p.tes", "in"], source, input)
}

const PROGRAM: &str = r#"typed((x, y): (Int, Int), k: Int) → Int ← k × (x × x + y × y)

older(k: Int, (x, y): (Int, Int)) → Int ← k × (x - y)

untyped((x, y), k) ← x × k + y

nested((a, (_, b)): (Int, (String, Int)), (c, d): (Int, Int)) → Seq Int ← [a,b,c,d]

label((s, n): (String, Int)) → String ← f"{s}{n}"

shadow((x, y): (Int, Int)) → Int ← sum(map(((y, x)) ↦ x - y, [(x,y)]))

main((a, b): (Int, Int), words: Seq (String, Int)) → (Seq Int, Seq Int, Seq String) ←
  first ← [typed((a,b),2),older(3,(a,b)),untyped((b,a),10),shadow((a,b))]
  (first, nested((1, ("x", 2)), (a, b)), map(label, words))
"#;

const INPUTS: [&str; 2] = [
    r#"[[3, 4], [["a", 1], ["b", 2]]]"#,
    r#"[[9223372036854775807, 0], []]"#,
];

#[test]
fn they_run() {
    let (ok, text) = run(PROGRAM, INPUTS[0]);
    assert!(ok, "{text}");
    assert_eq!(
        text.trim(),
        r#"⟨result: ([50, -3, 43, 1], [1, 2, 3, 4], ["a1", "b2"])⟩"#
    );
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], PROGRAM, "");
    assert!(ok, "{text}");
    assert_eq!(
        tessera::format::format(PROGRAM, Language::Today).unwrap(),
        PROGRAM
    );
    let tree = tessera::syntax_tree::parse(PROGRAM, Language::Today);
    assert!(tree.problems.is_empty(), "{:?}", tree.problems);
}

#[test]
fn contracts_name_the_parts() {
    let source = "gap((lo, hi): (Int, Int)) → Int
  spec
    requires lo ≤ hi
    requires lo ≥ 0
    ensures result = hi - lo
  ← hi - lo

main((a, b): (Int, Int)) → Int ← gap((a, b))
";
    let (ok, text) = run(source, "[[3, 10]]");
    assert!(ok, "{text}");
    assert_eq!(text.trim(), "⟨result: 7⟩");
    let (ok, text) = run(source, "[[10, 3]]");
    assert!(!ok && text.contains("precondition was false"), "{text}");
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], source, "");
    assert!(ok, "{text}");
    assert!(text.contains("p.tes:gap: no counterexample in"), "{text}");

    let broken = source.replace("← hi - lo", "← hi - lo - 1");
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], &broken, "");
    assert!(!ok, "{text}");
    assert!(
        text.contains("refuted: (lo, hi) = (0, 0) returns -1, which breaks `ensures"),
        "{text}"
    );
}

#[test]
fn mistakes_are_explained() {
    for (head, body, at, message) in [
        ("f((x, y), x)", "x", "1:11", "duplicate parameter"),
        ("f((x, (y, x)))", "x", "1:3", "duplicate parameter"),
        (
            "f((x))",
            "x",
            "1:5",
            "a tuple pattern needs two or more parts, as in f((a, b))",
        ),
        ("f((x, 1))", "x", "1:7", "expected an identifier"),
        (
            "f((x, y z))",
            "x",
            "1:9",
            "expected ',' or ')' in a tuple pattern",
        ),
        (
            "f((x, y): (Int, Int), z)",
            "x",
            "1:23",
            "give every parameter a type, or none of them",
        ),
    ] {
        let source = format!("{head} ← {body}\n\nmain(n: Int) → Int ← n\n");
        let (ok, text) = run(&source, "[1]");
        assert!(!ok, "{head}: {text}");
        assert!(
            text.contains(&format!("p.tes:{at}: {message}")),
            "{head}: {text}"
        );
    }
    let mismatch = "destructuring pattern does not match product kind, arity or field order of";
    for (ty, argument) in [("(Int, Int, Int)", "(n, n, n)"), ("Int", "n")] {
        let source =
            format!("f((x, y): {ty}) → Int ← x + y\n\nmain(n: Int) → Int ← f({argument})\n");
        let (ok, text) = run(&source, "[1]");
        assert!(!ok, "{ty}: {text}");
        assert!(
            text.contains(&format!("p.tes:line 1: {mismatch} {ty}")),
            "{text}"
        );
    }
}

#[test]
fn a_smaller_part_ends_recursion() {
    let source = "type Tree ← Leaf | Node(Tree, Tree)

leaves(t: Tree, (one, more): (Int, Int)) → Int ← match t
  Leaf → one
  Node(l, r) → leaves(l, (one, more)) + leaves(r, (more, one))

main(a: Int, b: Int) → Int ← leaves(Node(Leaf, Node(Leaf, Leaf)), (a, b))
";
    let (ok, text) = run(source, "[3, 4]");
    assert!(ok, "{text}");
    assert_eq!(text.trim(), "⟨result: 10⟩");

    // A new tuple around a smaller part does not count as smaller.
    let source = "type Tree ← Leaf | Node(Tree, Tree)

size((t, name): (Tree, String)) → Int ← match t
  Leaf → 1
  Node(l, r) → size((l, name)) + size((r, name))

main(n: Int) → Int ← size((Leaf, \"\"))
";
    let (ok, text) = run(source, "[1]");
    assert!(!ok, "{text}");
    assert!(
        text.contains("size can call itself again without a smaller argument"),
        "{text}"
    );
}

/// The names are found by the tools that work on names.
#[test]
fn names_resolve_to_the_pattern() {
    let source = "dist((x, (y, _)): (Int, (Int, n)), k: Int) → Int ← x + y + k\n";
    let symbols = tessera::names::symbols(source, Language::Today);
    let names: Vec<_> = symbols
        .iter()
        .filter(|s| s.kind == tessera::names::Kind::Parameter)
        .map(|s| (s.name.as_str(), s.references.len()))
        .collect();
    assert_eq!(names, [("x", 1), ("y", 1), ("k", 1)]);

    let source = "dist((x, y), k) ← x × x + y + k\nmain(xs) ← dist((sum(xs), length(xs)), 2)\n";
    let (_, renamed) = tessera::names::rename(source, Language::Today, 0, 6, "width").unwrap();
    assert_eq!(
        renamed,
        source
            .replace("(x, y)", "(width, y)")
            .replace("x × x", "width × width")
    );
    let typed = "dist((x, y): (Int, Int)) → Int ← x + y\n";
    let (_, renamed) = tessera::names::rename(typed, Language::Today, 0, 37, "a").unwrap();
    assert_eq!(renamed, "dist((a, y): (Int, Int)) → Int ← a + y\n");
}

#[test]
fn tests_and_effects_see_through_them() {
    let source = "add((a, b), k) ← a + b + k

times((a, b): (Int, Int)) → Int ← a × b

test \"add\"
  assert add((1, 2), 3) = 6

test times
  ((2, 3)) ⇒ 6

property \"swap\"
  for a : Int[0..9], b : Int[0..9]
    assert times((a, b)) = times((b, a))
";
    let (ok, text) = on(&["test", "p.tes"], source, "");
    assert!(ok, "{text}");
    assert!(text.contains("3 passed; 0 failed"), "{text}");

    let source = "use std.time

late((a, b): (Int, Int)) → Int
  effects
    io.stdout
  ← length(f\"{time.monotonicNow()}{a}{b}\")
";
    let (ok, text) = on(&["check", "p.tes"], source, "");
    assert!(!ok && text.contains("time.monotonic"), "{text}");
}

#[test]
fn stock_builds_agree() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), PROGRAM).unwrap();
    let (ok, text) = tessera(
        dir.path(),
        &["build", "--backend", "rust", "p.tes", "-o", "p"],
    );
    assert!(ok, "{text}");
    for input in INPUTS {
        fs::write(dir.path().join("in"), input).unwrap();
        let output = Command::new(dir.path().join("p"))
            .stdin(fs::File::open(dir.path().join("in")).unwrap())
            .output()
            .unwrap();
        let (ok, expected) = tessera(dir.path(), &["run", "p.tes", "in"]);
        assert!(ok, "{input}: {expected}");
        // The square of the largest I64 needs more than 64 bits.
        let limited = input == INPUTS[1];
        assert_eq!(output.status.success(), !limited, "{input}: {output:?}");
        if limited {
            let error = String::from_utf8(output.stderr).unwrap();
            assert!(
                error.contains("this Int needs more than 64 bits"),
                "{error}"
            );
        } else {
            assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        }
    }
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn native_builds_agree() {
    let packaged = packaged::Packaged::new();
    let mut program = packaged.program("tuples", PROGRAM);
    program.stock = false;
    let inputs = INPUTS.map(|input| ("", input));
    let (runs, limited) = packaged.compare_counted(&program, &inputs);
    assert!(runs.iter().all(|run| run.status.success()));
    // The square of the largest I64 needs more than 64 bits.
    assert_eq!(limited, 1);
}
