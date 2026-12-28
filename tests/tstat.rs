//! examples/packages/tstat: benchmark summaries and comparisons.

#[path = "support/builds.rs"]
mod builds;

use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::Path,
    process::{Command, Output},
};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const FILES: [&str; 3] = ["before.csv", "after.csv", "missing.csv"];

struct Tables(tempfile::TempDir);

impl Tables {
    fn new(before: &str, after: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILES[0]), before).unwrap();
        std::fs::write(dir.path().join(FILES[1]), after).unwrap();
        Self(dir)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("run")
            .arg(Path::new(ROOT).join("examples/packages/tstat"))
            .args(["--args", "--stdout"])
            .arg(format!("--fs-root={}", self.0.path().display()))
            .args(FILES.map(|name| format!("--read={name}")))
            .arg("--")
            .args(args)
            .output()
            .unwrap()
    }

    /// The printed table, without the launcher's result line.
    fn report(&self, args: &[&str]) -> String {
        let output = self.run(args);
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        text.strip_suffix("⟨result: Ok(())⟩\n").unwrap().to_owned()
    }

    fn error(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(!output.status.success() && output.stdout.is_empty());
        let text = String::from_utf8(output.stderr).unwrap();
        let text = text.trim().strip_prefix("entry returned Err(\"").unwrap();
        text.strip_suffix("\")").unwrap().to_owned()
    }
}

const COLUMNS: [&str; 4] = ["--by", "bench", "--value", "ms"];

#[test]
fn summarizes_and_compares_groups() {
    let tables = Tables::new(
        "bench,ms\nsort,3\nparse,1.5\nsort,1\n\"a, \"\"b\"\"\",7\nparse,2.5\n",
        "ms,bench\n4,sort\n0,new\n1,parse\n",
    );
    let summary = [&["summary", "before.csv"], &COLUMNS[..]].concat();
    assert_eq!(
        tables.report(&summary),
        "group,count,mean,median,stddev,min,max\n\
         \"a, \"\"b\"\"\",1,7,7,0,7,7\n\
         parse,2,2,2,0.5,1.5,2.5\n\
         sort,2,2,2,1,1,3\n"
    );
    let compare = [&["compare", "before.csv", "after.csv"], &COLUMNS[..]].concat();
    assert_eq!(
        tables.report(&compare),
        "group,before,after,change,status\n\
         \"a, \"\"b\"\"\",7,,,only before\n\
         new,,0,,only after\n\
         parse,2,1,-50,both\n\
         sort,2,4,100,both\n"
    );
}

#[test]
fn errors_say_where_the_problem_is() {
    let tables = Tables::new("bench,ms\nsort,4\nsort,fast\n", "");
    for (args, message) in [
        (
            &["summary", "before.csv", "--by", "bench", "--value", "ms"][..],
            "before.csv, row 2, column ms: expected a number, found 'fast'",
        ),
        (
            &["summary", "before.csv", "--by", "name", "--value", "ms"],
            "before.csv: no such column: name",
        ),
        (
            &["summary", "after.csv", "--by", "bench", "--value", "ms"],
            "after.csv: the file is empty",
        ),
        (
            &["summary", "missing.csv", "--by", "bench", "--value", "ms"],
            "missing.csv: cannot read the file: NotFound",
        ),
    ] {
        assert_eq!(tables.error(args), message);
    }
    assert!(tables.error(&[]).starts_with("usage: tstat summary FILE"));
}

/// Values by group from a real result file, and the same data as CSV.
fn convert(name: &str) -> (BTreeMap<String, Vec<f64>>, String) {
    let file = Path::new(ROOT)
        .join("performance/native-ir/research")
        .join(name);
    let mut groups = BTreeMap::<String, Vec<f64>>::new();
    let mut table = "bench,ms\n".to_owned();
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let group = ["chain", "case", "backend", "policy"].map(|key| row[key].as_str().unwrap());
        let group = group.join(", ");
        let ms = row["ns"].as_f64().unwrap() / 1e6;
        table += &format!("\"{group}\",{ms}\n");
        groups.entry(group).or_default().push(ms);
    }
    (groups, table)
}

fn median(values: &[f64]) -> f64 {
    let mut values = values.to_vec();
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    (values[half] + values[values.len() - 1 - half]) / 2.0
}

#[test]
fn real_result_files_match_an_independent_calculation() {
    let (before, before_table) = convert("pipeline.jsonl");
    let (after, after_table) = convert("pipeline-repeat.jsonl");
    let tables = Tables::new(&before_table, &after_table);
    let near = |found: &str, expected: f64| {
        let found: f64 = found.parse().unwrap();
        let tolerance = 1e-9 * expected.abs().max(1.0);
        assert!((found - expected).abs() <= tolerance, "{found} {expected}");
    };
    for (file, groups) in [("before.csv", &before), ("after.csv", &after)] {
        let report = tables.report(&[&["summary", file], &COLUMNS[..]].concat());
        assert_eq!(report.lines().count(), groups.len() + 1);
        for (line, (group, values)) in report.lines().skip(1).zip(groups) {
            let fields = line.strip_prefix(&format!("\"{group}\",")).unwrap();
            let fields: Vec<&str> = fields.split(',').collect();
            let count = values.len() as f64;
            let mean = values.iter().sum::<f64>() / count;
            let squares = values.iter().map(|x| (x - mean).powi(2)).sum::<f64>();
            assert_eq!(fields[0], values.len().to_string());
            near(fields[1], mean);
            near(fields[2], median(values));
            near(fields[3], (squares / count).sqrt());
            near(fields[4], values.iter().copied().fold(f64::MAX, f64::min));
            near(fields[5], values.iter().copied().fold(f64::MIN, f64::max));
        }
    }
    let report = tables.report(&[&["compare", "before.csv", "after.csv"], &COLUMNS[..]].concat());
    assert_eq!(report.lines().count(), before.len() + 1);
    for (line, (group, values)) in report.lines().skip(1).zip(&before) {
        let fields = line.strip_prefix(&format!("\"{group}\",")).unwrap();
        let fields: Vec<&str> = fields.split(',').collect();
        let (old, new) = (median(values), median(&after[group]));
        near(fields[0], old);
        near(fields[1], new);
        near(fields[2], (new - old) / old * 100.0);
        assert_eq!(fields[3], "both");
    }
}

#[test]
fn arguments_come_in_any_order_and_mistakes_are_explained() {
    let tables = Tables::new(
        "bench,ms\nsort,-2\nparse,0\n",
        "bench,ms\nsort,-1\nparse,1\n",
    );
    // The change is relative to the size of the first median, if it has one.
    assert_eq!(
        tables.report(&[
            "compare",
            "--value",
            "ms",
            "before.csv",
            "--by",
            "bench",
            "after.csv"
        ]),
        "group,before,after,change,status\nparse,0,1,,both\nsort,-2,-1,50,both\n"
    );
    for (args, message) in [
        (
            &["summary", "before.csv", "--by"][..],
            "--by needs a column name",
        ),
        (
            &["summary", "before.csv", "--b", "ms"],
            "unknown option --b",
        ),
        (&["summary", "before.csv", "--by", "bench"], "usage: "),
        (
            &["compare", "before.csv", "--by", "bench", "--value", "ms"],
            "usage: ",
        ),
    ] {
        let found = tables.error(args);
        assert!(found.starts_with(message), "{found}");
    }
}

#[test]
fn package_passes_check() {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--no-lean"])
        .arg(Path::new(ROOT).join("examples/packages/tstat"))
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(output.status.success(), "{text}");
}

fn words<'a>(words: &[&'a str]) -> Vec<&'a std::ffi::OsStr> {
    words
        .iter()
        .map(|word| std::ffi::OsStr::new(*word))
        .collect()
}

#[test]
fn native_build_prints_the_same_reports_and_errors() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let (_, before) = convert("pipeline.jsonl");
    let (_, after) = convert("pipeline-repeat.jsonl");
    let tables = Tables::new(&before, &after);
    std::fs::write(tables.0.path().join("bad.csv"), "bench,ms\nsort,fast\n").unwrap();
    let package = Path::new(ROOT).join("examples/packages/tstat");
    let tessera = env!("CARGO_BIN_EXE_tessera");
    for backend in builds::backends() {
        let binary = tables.0.path().join(backend);
        let columns = COLUMNS.map(OsStr::new);
        let built = Command::new(tessera)
            .args(["build", "--backend", backend])
            .arg(&package)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        for args in [
            [&words(&["summary", "before.csv"]), &columns[..]].concat(),
            [
                &words(&["compare", "before.csv", "after.csv"]),
                &columns[..],
            ]
            .concat(),
            [&words(&["summary", "bad.csv"]), &columns[..]].concat(),
            [&words(&["summary", "missing.csv"]), &columns[..]].concat(),
            words(&["summary", "before.csv", "--by"]),
            words(&[]),
            vec![OsStr::from_bytes(b"\xff")],
        ] {
            let mut run = Command::new(tessera);
            run.arg("run").arg(&package);
            let [native, interpreted] = [Command::new(&binary), run].map(|mut command| {
                command
                    .args(["--args", "--stdout"])
                    .arg(format!("--fs-root={}", tables.0.path().display()))
                    .args(["--read=before.csv", "--read=after.csv", "--read=bad.csv"])
                    .args(["--read=missing.csv", "--"])
                    .args(&args)
                    .output()
                    .unwrap()
            });
            assert_eq!(native, interpreted, "{args:?}");
        }
    }
}

#[test]
fn its_own_tests_pass() {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("test")
        .arg(Path::new(ROOT).join("examples/packages/tstat"))
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}");
    assert!(
        text.contains("PASS src/arguments::test parse [\"one file\"]"),
        "{text}"
    );
}
