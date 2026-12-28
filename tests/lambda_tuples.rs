//! A lambda parameter can take a tuple apart: `((a, b)) ↦ a + b`.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text)
}

const PROGRAM: &str = r#"use std.seq

apply(f: ((Int, Int) → Int), a: Int) → Int ← f((a, a + 1))

entry(f: (Int × (Int, String) → Int)) → Int ← f(1, (2, "abc"))

main(xs: Seq (Int, Int)) → Seq String ←
  a ← 100
  sums ← map(((a, b)) ↦ a + b, xs)
  first ← xs → map(((x, _)) ↦ x)
  nested ← map(((i, (p, q))) ↦ i * (p - q) + a, seq.mapIndexed((i, item) ↦ (i, item), xs))
  dot ← fold((total, (x, y)) ↦ total + x * y, 0, xs)
  kept ← filter(((x, y)) ↦ x < y, xs)
  words ← map(((x, y)) ↦ f"{x}-{map(((y, x)) ↦ y - x, [(y, x)])}", xs)
  [f"{sums}", f"{first}", f"{nested}", f"{dot}", f"{kept}", f"{words}", f"{apply(((_, y)) ↦ y, a)}", f"{entry((n, (m, s)) ↦ n + m + length(s))}"]
"#;

#[test]
fn tuple_parameters_run_the_same_in_a_native_build() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("main.tes"), PROGRAM).unwrap();
    fs::write(dir.join("input"), "[[[1, 2], [4, 3]]]").unwrap();
    let expected = concat!(
        r#"⟨result: ["[3, 7]", "[1, 4]", "[100, 101]", "14", "[(1, 2)]", "#,
        r#""[\"1-[1]\", \"4-[-1]\"]", "101", "6"]⟩"#
    );
    let (_, found) = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(found.trim(), expected);
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
        let native = Command::new(dir.join(backend))
            .stdin(fs::File::open(dir.join("input")).unwrap())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(native.stdout).unwrap().trim(), expected);
    }
}

#[test]
fn mistakes_are_explained() {
    let dir = tempfile::tempdir().unwrap();
    for (lambda, expected) in [
        ("(a, b) ↦ a", "write `((a, b)) ↦ …`"),
        ("((a, a)) ↦ a", "duplicate lambda parameter a"),
        ("((a, b, c)) ↦ a", "does not match product kind"),
        ("((a, b)) ↦ c", "unknown name 'c'"),
    ] {
        let source = format!("main(xs: Seq (Int, Int)) → Seq Int ← map({lambda}, xs)\n");
        fs::write(dir.path().join("main.tes"), source).unwrap();
        let (passed, text) = tessera(dir.path(), &["check", "main.tes", "--no-lean"]);
        assert!(!passed && text.contains(expected), "{lambda}: {text}");
    }
}

/// Taking a tuple apart does not hide what the body does.
#[test]
fn effects_of_the_body_still_count() {
    let dir = tempfile::tempdir().unwrap();
    let source = "use std.time

main(xs: Seq (Int, Int)) → Seq Int
  effects
    io.stdout
  ← map(((a, b)) ↦ length(f\"{time.monotonicNow()}\") + a + b, xs)
";
    fs::write(dir.path().join("main.tes"), source).unwrap();
    let (passed, text) = tessera(dir.path(), &["check", "main.tes", "--no-lean"]);
    assert!(!passed && text.contains("time.monotonic"), "{text}");
}
