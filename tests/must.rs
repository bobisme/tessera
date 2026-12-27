//! `must(x)` gives the value of an `Ok` or `Some`, or stops the program with the error (bn-1387b).
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[path = "support/rust_backend.rs"]
#[allow(dead_code)]
mod rust_backend;

/// Run it with the file `in`, if there is one, as its input.
fn call(dir: &Path, program: &Path, args: &[&str]) -> (bool, String, String) {
    let mut command = Command::new(program);
    if let Ok(input) = fs::File::open(dir.join("in")) {
        command.stdin(input);
    }
    let output = command.current_dir(dir).args(args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap().trim().to_owned();
    (
        output.status.success(),
        text(output.stdout),
        text(output.stderr),
    )
}

fn tessera(dir: &Path, args: &[&str]) -> (bool, String, String) {
    call(dir, Path::new(env!("CARGO_BIN_EXE_tessera")), args)
}

/// Before the bodies: an error of each kind.
const ERRORS: &str = r#"use std.text
type Bad ← Far(Int) | Near
words(n: Int) → Result Int String ← if n > 1 then Ok(n) else Err("no such thing")
own(n: Int) → Result Int Bad ← if n > 1 then Ok(n) else Err(Far(n))
record(n: Int) → Result Int ⟨at: Int ∥ why: String⟩ ← if n > 1 then Ok(n) else Err(⟨at: n ∥ why: "x"⟩)
option(n: Int) → Option Int ← if n > 1 then Some(n) else None()
"#;

/// What stands after `main(n: Int) → T ←`, its value for 2, and the error for 1.
const BODIES: &[(&str, &str, &str, &str)] = &[
    ("Int", "must(words(n)) + 1", "3", "no such thing"),
    ("Int", "n → words → must", "2", "no such thing"),
    ("Int", "must(own(n))", "2", "Far(1)"),
    ("Int", "must(record(n))", "2", "⟨at: 1 ∥ why: \"x\"⟩"),
    ("Int", "must(option(n))", "2", "there is no value"),
    (
        "Seq Int",
        "map(must, map(option, [n + 1, n]))",
        "[3, 2]",
        "there is no value",
    ),
    (
        "Int",
        "fold((s, x) ↦ s + must(words(x)), 0, [n, 3])",
        "5",
        "no such thing",
    ),
    (
        "I64",
        "must(Some(toI64(n))) + must(mapErr(e ↦ f\"{e}!\", words(n)) → (r ↦ map(toI64, [must(r)])[0] → Some))",
        "4",
        "no such thing!",
    ),
];

#[test]
fn the_value_or_a_stop_with_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (at, (ty, body, value, error)) in BODIES.iter().enumerate() {
        let source = format!("{ERRORS}main(n: Int) → {ty} ← {body}\n");
        fs::write(dir.join("p.tes"), source).unwrap();
        let mut engines = vec![];
        if let Some(rust) = rust_backend::asked() {
            let app = format!("app{at}");
            let args = ["build", "--backend", rust, "p.tes", "-o", &app];
            let built = tessera(dir, &args);
            assert!(built.0, "{body}: {built:?}");
            engines.push((dir.join(app), vec![]));
        }
        engines.push((
            env!("CARGO_BIN_EXE_tessera").into(),
            vec!["run", "p.tes", "-"],
        ));
        for (program, args) in engines {
            let run = |input: &str| {
                fs::write(dir.join("in"), format!("[{input}]")).unwrap();
                call(dir, &program, &args)
            };
            let good = (true, format!("⟨result: {value}⟩"), String::new());
            assert_eq!(run("2"), good, "{body}");
            let bad = (false, String::new(), format!("must: {error}"));
            assert_eq!(run("1"), bad, "{body}");
        }
    }
}

#[test]
fn the_report_names_the_places_and_the_class() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let report = |source: &str, args: &[&str]| -> Value {
        fs::write(dir.join("p.tes"), source).unwrap();
        let args = [&["run"], args, &["--json", "p.tes", "in"]].concat();
        let (ok, _, error) = tessera(dir, &args);
        assert!(!ok);
        serde_json::from_str(&error).unwrap()
    };
    fs::write(dir.join("in"), "[1]").unwrap();
    let failure = report(
        "f(o: Option Int) → Int ←\n  must(o)\nmain(n: Int) → Int ←\n  f(if n > 1 then Some(n) else None())\n",
        &[],
    );
    assert_eq!(failure["class"], "precondition");
    assert_eq!(failure["operation"], "must");
    assert_eq!(failure["message"], "must: there is no value");
    assert_eq!(failure["declaration"]["line"], 2);
    assert_eq!(failure["call"]["line"], 4);
    // As for readText, which this replaces.
    fs::write(dir.join("in"), json!(["absent"]).to_string()).unwrap();
    let grants = ["--fs-root=.", "--read=absent"];
    for (call, operation) in [
        ("must(fs.tryReadText(p))", "must"),
        ("fs.readText(p)", "readText"),
    ] {
        let source = format!("use std.fs\nmain(p: String) → String ← {call}\n");
        let failure = report(&source, &grants);
        assert_eq!(failure["class"], "host_operation", "{failure}");
        assert_eq!(failure["operation"], operation);
        assert_eq!(failure["message"], format!("{operation}: NotFound"));
        assert_eq!(failure["declaration"]["line"], 2);
    }
}

#[test]
fn what_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (source, message) in [
        ("main(n: Int) → Int ← must(n)", "must does not accept Int"),
        (
            "main(s: Secret (Option Int)) → Int ← must(s)",
            "must cannot disclose Secret data",
        ),
        (
            "f(s: Secret String) → Result Int (Secret String) ← Err(s)\nmain(s: Secret String) → Int ← must(f(s))",
            "must cannot disclose Secret data",
        ),
    ] {
        fs::write(dir.join("p.tes"), source).unwrap();
        let (ok, said, error) = tessera(dir, &["check", "--no-lean", "p.tes"]);
        assert!(!ok && (said + &error).contains(message), "{source}");
    }
    // The part of a value that it gives is smaller than the value.
    let source = "type L ← End | More(Int, Option L)\nlast(l: L) → Int ← match l\n  End → 0\n  More(_, rest) → last(must(rest))\nmain(n: Int) → Int ← last(More(n, Some(End())))\n";
    fs::write(dir.join("p.tes"), source).unwrap();
    let (ok, said, error) = tessera(dir, &["check", "--no-lean", "p.tes"]);
    assert!(ok, "{said}{error}");
    // The program's own function comes first.
    fs::write(dir.join("in"), "[1]").unwrap();
    let source = "must(n: Int) → Int ← n + 1\nmain(n: Int) → Int ← must(n)\n";
    fs::write(dir.join("p.tes"), source).unwrap();
    let (ok, said, _) = tessera(dir, &["run", "p.tes", "in"]);
    assert!(ok && said == "⟨result: 2⟩", "{said}");
}

/// Until a built program can stop with a text that it makes while it runs.
#[test]
#[cfg(feature = "native-images")]
fn a_native_build_refuses_it_by_name_and_place() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = "main(n: Int) → Int ←\n  m ← n + 1\n  must(Some(m))\n";
    fs::write(dir.join("p.tes"), source).unwrap();
    for backend in ["cranelift", "llvm"] {
        let args = ["build", "--backend", backend, "p.tes", "-o", "app"];
        let (ok, said, error) = tessera(dir, &args);
        let said = said + &error;
        assert!(!ok && said.contains("p.tes:3:"), "{backend}: {said}");
        assert!(said.contains("'must'"), "{backend}: {said}");
        assert!(said.contains("tessera run"), "{backend}: {said}");
        assert!(!dir.join("app").exists());
    }
}
