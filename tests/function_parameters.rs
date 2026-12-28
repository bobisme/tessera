//! Parameters that declare a function type, such as `f: (Int → Bool)`.

#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

fn tessera(args: &[&str], dir: &Path) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

/// What `run` prints for the input 3, and what `check` prints.
fn both(source: &str) -> ((bool, String), (bool, String)) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), "3").unwrap();
    (
        tessera(&["run", "p.tes", "in"], dir.path()),
        tessera(&["check", "p.tes"], dir.path()),
    )
}

fn accepts(source: &str, result: &str) {
    let (run, check) = both(source);
    assert_eq!(run, (true, format!("⟨result: {result}⟩\n")), "{source}");
    assert!(check.0, "{source}\n{}", check.1);
    assert!(
        check.1.contains("type checked for any function"),
        "{}",
        check.1
    );
}

#[test]
fn a_parameter_can_be_a_function_in_any_position() {
    accepts(
        "applyTo(f: (Int → Bool), x: Int) → Bool ← f(x)\nmain(x: Int) → Bool ← applyTo(n ↦ n > 0, x)\n",
        "true",
    );
    accepts(
        "apply(x: Int, f: (Int × Int → Int)) → Int ← f(x, x + 1)\nmain(x: Int) → Int ← apply(x, (a, b) ↦ a × b)\n",
        "12",
    );
    accepts(
        "twice(f: (() → Int)) → Int ← f() + f()\nmain(x: Int) → Int ← twice(() ↦ x)\n",
        "6",
    );
}

#[test]
fn a_function_type_can_have_a_name() {
    accepts(
        "type Test ← Int → Bool\napplyTo(f: Test, x: Int) → Bool ← f(x)\nmain(x: Int) → Bool ← applyTo(n ↦ n > 0, x)\n",
        "true",
    );
}

#[test]
fn named_and_partly_applied_functions_can_be_passed() {
    accepts(
        "applyTo(f: (Int → Int), x: Int) → Int ← f(x)\ndouble(x: Int) → Int ← x × 2\nadd(a: Int, b: Int) → Int ← a + b\nmain(x: Int) → Int ← applyTo(double, x) + applyTo(add(10), x)\n",
        "19",
    );
}

#[test]
fn a_function_can_be_forwarded_and_given_to_map_and_fold() {
    accepts(
        "inner(f: (Int → Int), x: Int) → Int ← f(x)\nouter(f: (Int → Int), x: Int) → Int ← inner(f, x) + inner(n ↦ f(n) + 1, x)\nmain(x: Int) → Int ← outer(n ↦ n × n, x)\n",
        "19",
    );
    accepts(
        "total(f: (Int → Int), g: (Int × Int → Int), xs: Seq Int) → Int ← fold(g, 0, map(f, xs))\nmain(x: Int) → Int ← total(n ↦ n + 1, (a, b) ↦ a + b, [x, 2])\n",
        "7",
    );
    accepts(
        "outer(f: ((Int → Int) → Int)) → Int ← f(n ↦ n + 1)\nmain(x: Int) → Int ← outer(g ↦ g(x))\n",
        "4",
    );
}

#[test]
fn a_function_type_can_use_records_variants_and_lists() {
    accepts(
        "type Shape ← Circle(Int) | Square(Int)\ntype Row ← ⟨name: String ∥ size: Int⟩\nmeasure(f: (Shape → Result Row String), shapes: Seq Shape) → Seq (Result Row String) ← map(s ↦ f(s), shapes)\narea(shape: Shape) → Result Row String ←\n  match shape\n    Circle(_) → Err(\"round\")\n    Square(a) → Ok(⟨name: \"square\" ∥ size: a × a⟩)\nmain(x: Int) → Seq (Result Row String) ← measure(area, [Circle(1), Square(x)])\n",
        "[Err(\"round\"), Ok(⟨name: \"square\" ∥ size: 9⟩)]",
    );
    // The declared result gives the empty list its type.
    accepts(
        "pick(f: (Int → Seq Int), x: Int) → Seq Int ← f(x)\nmain(x: Int) → Seq Int ← pick(n ↦ [], x)\n",
        "[]",
    );
}

#[test]
fn a_function_with_another_type_is_refused() {
    let apply = "applyTo(f: (Int → Bool), x: Int) → Bool ← f(x)\n";
    for (argument, expected) in [
        (
            "n ↦ n + 1",
            "'f: (Int → Bool)' (result): expected Bool, got Int",
        ),
        ("n ↦ n = \"a\"", "got Int and String"),
        (
            "(a, b) ↦ a > b",
            "expected a function of 1 argument, got a function of 2 arguments",
        ),
        ("3", "'f: (Int → Bool)': expected a function"),
    ] {
        let source = format!("{apply}main(x: Int) → Bool ← applyTo({argument}, x)\n");
        let (run, check) = both(&source);
        assert!(!run.0 && run.1.contains(expected), "{argument}: {}", run.1);
        assert!(!check.0 && check.1.contains(expected), "{}", check.1);
    }
}

#[test]
fn a_body_is_checked_without_a_call() {
    for (body, result, expected) in [
        (
            "f(\"a\")",
            "Bool",
            "p.tes:1: helper 'applyTo', 'f: (Int → Bool)' (argument 1): expected Int, got String",
        ),
        ("f(x)", "Int", "p.tes:line 1: expected Int, got Bool"),
    ] {
        let source = format!(
            "applyTo(f: (Int → Bool), x: Int) → {result} ← {body}\nmain(x: Int) → Int ← x\n"
        );
        let (_, (ok, text)) = both(&source);
        assert!(!ok && text.contains(expected), "{text}");
        assert!(!text.contains("checkedCaller"), "{text}");
        assert!(!text.contains("called from"), "{text}");
    }
}

#[test]
fn unsupported_function_types_say_so() {
    for (source, expected) in [
        (
            "applyTo(f: (Int → (Int → Bool)), x: Int) → Int ← x\nmain(x: Int) → Int ← applyTo(n ↦ (m ↦ true), x)\n",
            "function 'f' cannot return a function yet",
        ),
        (
            "main(f: (Int → Bool)) → Bool ← f(1)\n",
            "'main' takes a function, so it can only be called from another function",
        ),
    ] {
        let ((ok, text), _) = both(source);
        assert!(!ok && text.contains(expected), "{text}");
    }
}

#[test]
fn a_function_type_can_come_from_another_module() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    write(
        "tessera.toml",
        "[package]\nname = \"rules\"\nversion = \"0.1.0\"\nedition = \"1\"\n",
    );
    write(
        "src/rules.tes",
        "pub type Verdict ← Keep(Int) | Drop\npub type Rule ← Int → Verdict\n\npub apply(rule: Rule, xs: Seq Int) → Seq Verdict ← map(x ↦ rule(x), xs)\n\npub above(x: Int) → Verdict ← if x > 0 then Keep(x) else Drop\n",
    );
    write(
        "src/main.tes",
        "use package.rules (Rule, Verdict, apply, above)\n\ntwice(rule: Rule, x: Int) → Seq Verdict ← apply(rule, [x, x - 1])\n\nmain() → Seq Verdict ← twice(above, 1)\n",
    );
    assert_eq!(
        tessera(&["run", "."], dir.path()),
        (true, "⟨result: [Keep(1), Drop()]⟩\n".into())
    );
    let (ok, text) = tessera(&["check", "."], dir.path());
    assert!(ok, "{text}");
    assert!(
        text.contains("rules.tes:apply: type checked for any"),
        "{text}"
    );
    // `Verdict` cannot be written in main.tes for every import, so only calls
    // check this body.
    assert!(
        text.contains("main.tes:twice: checked only where"),
        "{text}"
    );
}

#[test]
fn native_builds_agree_with_run() {
    let source = "inner(f: (Int → Int), x: Int) → Int ← f(x)\nouter(f: (Int → Int), x: Int) → Int ← inner(f, x) + inner(n ↦ f(n) + 1, x)\nmain(x: Int) → Int ← outer(n ↦ n × n, x)\n";
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), "3").unwrap();
    for backend in builds::backends() {
        let (ok, text) = tessera(
            &["build", "--backend", backend, "p.tes", "-o", backend],
            dir.path(),
        );
        assert!(ok, "{text}");
        let output = Command::new(dir.path().join(backend))
            .stdin(fs::File::open(dir.path().join("in")).unwrap())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "⟨result: 19⟩\n");
    }
}

const EACH: &str = "each(f: (Type a → Type b), xs: Seq (Type a)) → Seq (Type b) ← ";

/// `check` tries the body on types it knows nothing about.
fn accepts_any_type(source: &str, result: &str) {
    let (run, check) = both(source);
    assert_eq!(run, (true, format!("⟨result: {result}⟩\n")), "{source}");
    assert!(
        check.0 && check.1.contains("type checked for any types and function"),
        "{source}\n{}",
        check.1
    );
    assert!(!check.1.contains("CheckedCaller"), "{}", check.1);
}

#[test]
fn a_function_type_can_use_type_variables() {
    accepts_any_type(
        &format!(
            "{EACH}map(f, xs)\nmain(x: Int) → (Seq Int, Seq Bool) ← (each(n ↦ n + 1, [x, 1]), each(s ↦ s = \"\", [\"\"]))\n"
        ),
        "([4, 2], [true])",
    );
    accepts_any_type(
        "run(f: (Type s × Type a → Type s), seed: Type s, xs: Seq (Type a)) → Type s ← fold(f, seed, xs)\nmain(x: Int) → String ← run((s, n) ↦ f\"{s}{n}\", \"\", [x, 1])\n",
        "\"31\"",
    );
    // Each call has its own variables, also when no other argument separates
    // the start of one call from the next.
    accepts_any_type(
        &format!(
            "keep(f: (Type a → Bool), xs: Seq (Type a)) → Seq (Type a) ← filter(f, xs)\n{EACH}map(f, xs)\nboth(f: (Type a → Type b), g: (Type b → Bool), xs: Seq (Type a)) → Seq (Type b) ← keep(g, each(f, xs))\nmain(x: Int) → Seq String ← both(n ↦ f\"{{n}}\", s ↦ s ≠ \"1\", [x, 1])\n"
        ),
        "[\"3\"]",
    );
}

#[test]
fn type_variables_must_agree_with_the_call() {
    for (source, expected) in [
        (
            "same(f: (Type a → Type a), xs: Seq (Type a)) → Seq (Type a) ← map(f, xs)\nmain(x: Int) → Seq Bool ← same(n ↦ n > 1, [x])\n".to_owned(),
            "helper 'same', 'f: (Type a → Type a)' (result): Type 'a' from argument 2 is Int, but result has Bool",
        ),
        (
            format!("{EACH}xs\nmain(x: Int) → Seq Bool ← each(n ↦ n > 1, [x])\n"),
            "helper 'each' (result): cannot infer result symbol 'b' from the arguments",
        ),
    ] {
        let ((ok, text), _) = both(&source);
        assert!(!ok && text.contains(expected), "{text}");
    }
}

#[test]
fn check_says_what_a_body_assumes_about_its_types() {
    let total = "total(f: (Type a → Type a), xs: Seq (Type a)) → Type a ← f(xs[0]) + xs[1]\n";
    let (run, check) = both(&format!(
        "{total}main(x: Int) → Int ← total(n ↦ n * 2, [x, 1])\n"
    ));
    assert_eq!(run, (true, "⟨result: 7⟩\n".into()));
    let expected = "p.tes:line 1: add needs numbers, got Type a and Type a";
    assert!(check.0 && check.1.contains(expected), "{}", check.1);
    let (_, (ok, text)) =
        both("make(f: (Type a → Bool), x: Type a) → Type b ← x\nmain(x: Int) → Int ← x\n");
    assert!(!ok && text.contains("unbound output symbol 'b'"), "{text}");
}

#[test]
fn a_native_build_expands_generic_helpers() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("p.tes"),
        format!("{EACH}map(f, xs)\nmain(x: Int) → Seq Bool ← each(n ↦ n > 1, [x, 1])\n"),
    )
    .unwrap();
    for backend in builds::backends() {
        let (ok, text) = tessera(
            &["build", "--backend", backend, "p.tes", "-o", backend],
            dir.path(),
        );
        assert!(ok, "{text}");
        fs::write(dir.path().join("in"), "3").unwrap();
        let output = Command::new(dir.path().join(backend))
            .stdin(fs::File::open(dir.path().join("in")).unwrap())
            .output()
            .unwrap();
        assert_eq!(output.stdout, "⟨result: [true, false]⟩\n".as_bytes());
    }
}

/// A package can export a generic function that takes a function.
#[test]
fn generic_functions_work_across_modules() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lists.tes"),
        format!("pub {EACH}map(f, xs)\n"),
    )
    .unwrap();
    fs::write(
        dir.path().join("p.tes"),
        "use lists (each)\nmain(x: Int) → Seq Bool ← each(n ↦ n > 1, [x, 1])\n",
    )
    .unwrap();
    fs::write(dir.path().join("in"), "3").unwrap();
    let (ok, text) = tessera(&["run", "p.tes", "in"], dir.path());
    assert_eq!((ok, &*text), (true, "⟨result: [true, false]⟩\n"));
}

/// The state holds a long list whose items have a known length. Checking all of
/// it at each step took over a second in a native build.
#[test]
fn a_declared_step_does_not_visit_the_whole_state() {
    let start = "⟨n: 0 ∥ m: map(x ↦ [x], xs)⟩";
    let dir = tempfile::tempdir().unwrap();
    let count = 40_000;
    let input = serde_json::to_string(&[(0..count).collect::<Vec<i64>>()]).unwrap();
    fs::write(dir.path().join("in"), input).unwrap();
    for (name, source) in [
        (
            "fold",
            format!(
                "run(f: (Type s × Type a → Type s), seed: Type s, xs: Seq (Type a)) → Type s ← fold(f, seed, xs)\nmain(xs: Seq Int) → Int ← run((s, x) ↦ ⟨n: s.n + x ∥ m: s.m⟩, {start}, xs).n\n"
            ),
        ),
        (
            "tryFold",
            format!(
                "go(xs) ← tryFold((s, x) ↦ if x < 0 then Err(x) else Ok(⟨n: s.n + x ∥ m: s.m⟩), {start}, xs)\nmain(xs: Seq Int) → Int ← match go(xs)\n  Ok(s) → s.n\n  Err(x) → x\n"
            ),
        ),
    ] {
        fs::write(dir.path().join("p.tes"), &source).unwrap();
        for backend in builds::backends() {
            let name = &format!("{backend}-{name}");
            let (ok, text) = tessera(
                &["build", "--backend", backend, "p.tes", "-o", name],
                dir.path(),
            );
            assert!(ok, "{text}");
            let expected = format!("⟨result: {}⟩\n", count * (count - 1) / 2);
            for program in [env!("CARGO_BIN_EXE_tessera").into(), dir.path().join(name)] {
                let started = std::time::Instant::now();
                let mut command = Command::new(&program);
                command.current_dir(dir.path());
                if program.ends_with(name) {
                    command.stdin(fs::File::open(dir.path().join("in")).unwrap());
                } else {
                    command.args(["run", "p.tes", "in"]);
                }
                let output = command.output().unwrap();
                assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{name}");
                // Linear work takes well under 0.5 s; quadratic work takes over 7 s.
                let elapsed = started.elapsed();
                assert!(elapsed.as_secs() < 5, "{name} {program:?} took {elapsed:?}");
            }
        }
    }
}
