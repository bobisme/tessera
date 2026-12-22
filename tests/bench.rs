//! `tessera bench` times the last line of each `bench` declaration.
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

const SOURCE: &str = r#"use std.seq as seq

double(xs: Seq Int) → Seq Int ← seq.append(xs, xs)

grown() → Seq Int ← fold((xs, i) ↦ double(xs), [3], [1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20])

first(xs: Seq Int, at: Int) → Int ← xs[at] × 2 + at

# Setup builds a million items. The last line reads one of them.
bench "one item"
  xs ← grown()
  at ← 7
  first(xs, at)

test "first"
  assert first([5,6], 1) = 13
"#;

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|error| panic!("{error}: {text}"))
}

#[test]
fn setup_is_not_timed_and_a_baseline_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("x.tes"), SOURCE).unwrap();
    let common = ["bench", "x.tes", "--rounds", "6", "--json"];
    let (ok, text) = tessera(
        dir,
        &[&common[..], &["--save", "old", "--csv", "out.csv"]].concat(),
    );
    assert!(ok, "{text}");
    let report = json(&text);
    let row = &report["benchmarks"][0];
    assert_eq!(row["name"], "src/x::bench \"one item\"");
    let [value, low, high] = ["value", "low", "high"].map(|key| row["time"][key].as_f64().unwrap());
    assert!(low <= value && value <= high, "{text}");
    // Building the million items takes far longer than this.
    assert!(value < 50_000.0, "{text}");

    let csv = fs::read_to_string(dir.join("out.csv")).unwrap();
    assert!(csv.starts_with("bench,round,ns\n\"src/x::bench \"\"one item\"\"\",1,"));
    assert_eq!(
        csv.lines().count() as u64,
        1 + row["samples"].as_u64().unwrap()
    );

    // Edit the benchmark, and compare with the program that was saved.
    fs::write(dir.join("x.tes"), SOURCE.replace("at ← 7", "at ← 8")).unwrap();
    let (ok, text) = tessera(dir, &[&common[..], &["--against", "old"]].concat());
    assert!(ok, "{text}");
    let old = &json(&text)["benchmarks"][0]["baseline"];
    assert_eq!(old["benchmark_changed"], true);
    assert!(old["time"]["value"].as_f64().unwrap() > 0.0, "{text}");
    assert!(old["ratio"]["low"].as_f64() <= old["ratio"]["high"].as_f64());
}

#[test]
fn mistakes_are_explained_before_anything_is_compiled() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let good = "f(x: Int) → Int ← x\n";
    for (body, args, message) in [
        ("", &[][..], "no benchmarks; declare one with: bench"),
        (
            "bench \"a\"\n  x ← 1\n  f(x)\n",
            &["--only", "b"],
            "no bench has a title containing 'b'",
        ),
        (
            "bench \"a\"\n  x ← 1\n  f(x)\n",
            &["--against", "old"],
            "no baseline 'old'; make one with: tessera bench --save old",
        ),
        (
            "bench \"a\"\n  x ← 1\n  f(x)\n",
            &["--save", "../old"],
            "baseline name '../old' may use only",
        ),
        (
            "bench \"a\"\n  x ← 1\n  f(x)\n",
            &["--rounds", "2"],
            "--rounds takes a number from 6 to 1000",
        ),
        (
            "bench \"a\"\n  x ← 1\n",
            &[],
            "the last line of a bench is the expression to measure",
        ),
        (
            "bench \"a\"\n  f(1)\n  f(2)\n",
            &[],
            "line 4: a bench can have only one expression, and it must come last",
        ),
        (
            "use std.io as io\nbench \"a\"\n  io.print(\"x\")\n",
            &[],
            "a bench cannot use",
        ),
    ] {
        fs::write(dir.join("x.tes"), format!("{good}{body}")).unwrap();
        let (ok, text) = tessera(dir, &[&["bench", "x.tes"], args].concat());
        assert!(!ok && text.contains(message), "{body}{args:?}: {text}");
    }
}

#[test]
fn a_bench_is_not_a_test_and_bench_remains_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("x.tes"), SOURCE).unwrap();
    let (ok, text) = tessera(dir, &["test", "x.tes"]);
    assert!(ok && text.contains("1 passed; 0 failed"), "{text}");
    let (ok, text) = tessera(dir, &["fmt", "--check", "x.tes"]);
    assert!(ok, "{text}");
    fs::write(
        dir.join("y.tes"),
        "bench(x: Int) → Int ← x + 1\nmain(n: Int) → Int ← bench(n)\n",
    )
    .unwrap();
    fs::write(dir.join("in"), "4").unwrap();
    let (ok, text) = tessera(dir, &["run", "y.tes", "in"]);
    assert!(ok && text.contains('5'), "{text}");
}
