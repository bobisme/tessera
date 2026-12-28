//! `must(x)` gives the value of an `Ok` or `Some`, or stops the program with the error (bn-1387b).
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[cfg(all(feature = "native-images", target_os = "linux"))]
#[path = "support/packaged.rs"]
mod packaged;
#[cfg(all(feature = "native-images", target_os = "linux"))]
#[path = "support/run_and_builds.rs"]
mod run_and_builds;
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

/// Which case fails is an argument, so that one program has them all.
#[cfg(all(feature = "native-images", target_os = "linux"))]
const CASES: &str = r#"use std.text
type Bad ← Far(Int) | Near | Named(String, Seq Int)
type Tree ← Leaf(Result Int String) | Two(Tree, Tree)
option(k: Int, at: Int) → Option Int ← if k = at then None() else Some(k)
string(k: Int, at: Int) → Result Int String ← if k = at then Err(f"no {k}") else Ok(k)
fixed(k: Int, at: Int) → Result Int String ← if k = at then Err("fixed") else Ok(k)
empty(k: Int, at: Int) → Result Int String ← if k = at then Err("") else Ok(k)
number(k: Int, at: Int) → Result Int Int ← if k = at then Err(k - 9) else Ok(k)
float(k: Int, at: Int) → Result Int F64 ← if k = at then Err(k ÷ 8) else Ok(k)
rune(k: Int, at: Int) → Result Bool Rune ← if k = at then Err('é') else Ok(true)
own(k: Int, at: Int) → Result Int Bad ←
  if k = at then Err(Far(k)) else if k = at + 1 then Err(Near()) else if k = at + 2 then Err(Named("x", [k, 9])) else Ok(k)
record(k: Int, at: Int) → Result String ⟨at: Int ∥ why: String⟩ ← if k = at then Err(⟨at: k ∥ why: "a\"b"⟩) else Ok(f"{k}")
list(k: Int, at: Int) → Result (Seq String) (Seq String) ← if k = at then Err([f"{k}", "z"]) else Ok(map(i ↦ f"a{i}", 0..<3))
total(tree: Tree) → Int ← match tree
  Leaf(found) → must(found)
  Two(a, b) → total(a) + total(b)
guarded(k: Int) → Int
  spec
    requires must(string(k, 15)) > 0
  ← k
main(k: Int, name: String) → (Seq Int, String, Seq String, Bool, Int) ←
  kept ← f"{name}-{k}"
  named ← if k = 16 then Err(kept) else Ok(kept)
  numbers ← [must(option(k, 1)), must(string(k, 2)), k → fixed(_, 3) → must, must(empty(k, 4)), must(number(k, 5)), must(float(k, 6)), must(own(k, 7))]
  loop ← map(i ↦ must(string(i, k - 20)), 0..<4)
  folded ← fold((all, i) ↦ all + must(option(i, k - 30)), 0, 0..<4)
  tree ← total(Two(Leaf(string(k, 10)), Two(Leaf(Ok(1)), Leaf(string(k, 11)))))
  _ ← must(string(k, 12))
  nested ← must(must(if k = 13 then Err("outer") else Ok(option(k, 14))))
  ([..numbers, ..loop, folded, tree, nested, guarded(k), length(kept)], must(named), must(list(k, 17)), must(rune(k, 18)), length(must(record(k, 19))))
"#;

/// The text of an error is made while the program runs. The builds run with a
/// check of the heap: nothing is released twice or read after its release.
#[test]
#[cfg(all(feature = "native-images", target_os = "linux"))]
fn builds_stop_with_the_same_words() {
    let packaged = packaged::Packaged::new();
    let mut program = packaged.program("cases", CASES);
    program.stock = false; // It refuses `total`, which calls itself.
    let inputs: Vec<_> = (1..=33).map(|k| format!("[{k}, \"ñame\"]")).collect();
    let inputs: Vec<_> = inputs.iter().map(|input| ("", &**input)).collect();
    let runs = packaged.compare(&program, &inputs);
    let failed = runs.iter().filter(|run| !run.status.success()).count();
    // The others are 24 to 29, for which no case is made.
    assert_eq!(failed, 33 - 6, "{runs:?}");
}

/// Errors of the host, tasks, and what runs after the failure.
#[test]
#[cfg(all(feature = "native-images", target_os = "linux"))]
fn builds_stop_the_same_with_effects() {
    let packaged = packaged::Packaged::new();
    let root = packaged.dir.path();
    fs::write(root.join("there.txt"), "hello").unwrap();
    let source = r#"use std.fs
use std.io
use std.task
f(n: Int) → Result Int String ← if n > 1 then Ok(n) else Err(f"text {n}")
word(out: Result Int task.Stopped) → String ← match out
  Ok(_) → "ok"
  Err(_) → "stopped"
work(n: Int, i: Int) → Int ←
  _ ← task.yield()
  must(f(n - i))
first(n: Int, bytes: Bytes) → Result Int String ← if n > 1 then Ok(length(bytes)) else Err(f"few {length(bytes)}")
main(k: Int, n: Int) → Int ←
  _ ← must(io.tryPrint(f"case {k}"))
  match k
    0 → length(must(fs.tryReadText(if n > 1 then "there.txt" else "absent.txt")))
    1 → sum(task.mapConcurrent(3, work(n), 0..<2, []))
    2 → task.bracket(n, x ↦ must(f(x)), (x, out) ↦ io.printOrFail(f"released {x} {word(out)}"))
    _ → must(fs.withFile("there.txt", ReadOnly, file ↦ Ok(must(first(n, fs.readUpTo(3, file)?)))))
"#;
    let engines = run_and_builds::Engines::new(&packaged, "effects", source);
    let grants = [
        format!("--fs-root={}", root.display()),
        "--read=there.txt".into(),
        "--read=absent.txt".into(),
        "--stdout".into(),
    ];
    let words = ["NotFound", "text 1", "text 1", "few 3"];
    for (k, why) in words.iter().enumerate() {
        for json in [false, true] {
            let mut args: Vec<&str> = vec!["-"];
            args.extend(grants.iter().map(|grant| &**grant));
            args.extend(json.then_some("--json"));
            let good = engines.compare(&args, format!("[{k}, 5]").as_bytes());
            assert!(good.status.success(), "{k}: {good:?}");
            let bad = engines.compare(&args, format!("[{k}, 1]").as_bytes());
            let said = packaged::text(&bad.stderr);
            assert!(
                !bad.status.success() && said.contains(&format!("must: {why}")),
                "{said}"
            );
        }
    }
}

/// Directly behind an operation of the host, a build compiles the two as one
/// operation that stops. The last cases are those where it must not.
#[test]
#[cfg(all(feature = "native-images", target_os = "linux"))]
fn builds_stop_the_same_behind_an_operation() {
    let packaged = packaged::Packaged::new();
    let root = packaged.dir.path();
    let source = r#"use std.fs
use std.io
main(k: Int, p: String, xs: Seq Int) → Int ←
  _ ← must(io.print(f"case {k}"))
  match k
    0 → length(must(fs.tryReadText(p)))
    1 → length(must(fs.tryReadBytes(p, 5)))
    2 →
      _ ← must(fs.tryWriteText(p, "né"))
      length(must(fs.tryReadText(p)))
    3 →
      _ ← must(fs.tryRename(p, "there.txt"))
      1
    4 →
      read ← fs.tryReadText(p)
      n ← length(must(read))
      if isOk(read) then n else 0
    5 →
      read ← fs.tryReadText(p)
      sum(map(x ↦ x + length(must(read)), xs))
    _ →
      read ← fs.tryReadText(p)
      if length(xs) > 0 then length(must(read)) else 7
"#;
    let engines = run_and_builds::Engines::new(&packaged, "behind", source);
    let files = ["there.txt", "bad.txt", "none/new.txt"];
    let mut grants = vec![format!("--fs-root={}", root.display()), "--stdout".into()];
    for file in files {
        grants.extend([format!("--read={file}"), format!("--write={file}")]);
    }
    let mut failed = std::collections::BTreeSet::new();
    for k in 0..=6 {
        for file in ["there.txt", "bad.txt", "none/new.txt", "secret.txt"] {
            for (xs, json) in [("[]", false), ("[1, 2]", false), ("[1, 2]", true)] {
                let mut args: Vec<&str> = vec!["-"];
                args.extend(grants.iter().map(|grant| &**grant));
                args.extend(json.then_some("--json"));
                let input = format!("[{k}, {file:?}, {xs}]");
                let ran = engines.compare_on(&args, |command| {
                    // An earlier case may have moved or changed it.
                    fs::write(root.join("there.txt"), "hello").unwrap();
                    fs::write(root.join("bad.txt"), b"a\xff").unwrap();
                    fs::write(root.join("in"), &input).unwrap();
                    let input = fs::File::open(root.join("in")).unwrap();
                    command.stdin(input).output().unwrap()
                });
                if !ran.status.success() && !json {
                    failed.insert(packaged::text(&ran.stderr).trim().to_owned());
                }
            }
        }
    }
    let words = ["Denied", "InvalidUtf8(byteOffset: 1)", "NotFound"];
    let words = words.map(|why| format!("must: {why}"));
    assert!(failed.iter().eq(&words), "{failed:?}");
}
