//! Variants and sequences whose parts are keys can be map keys and set items.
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

const PROGRAM: &str = r#"use std.collections as c

type Color ← Red | Green | Custom(Int, String)
type Tree ← Leaf(Int) | Node(Seq Tree)

main(n: Int) → Seq String ←
  colors ← [Red(), Green(), Red(), Custom(n, "a"), Custom(n, "a"), Custom(n, "b")]
  table ← c.mapFromEntries([(Red(), 1), (Green(), 2), (Red(), 3)])
  paths ← c.mapFromEntries([(["a", "b"], 1), (["a"], 2), (["a", "b"], n)])
  trees ← c.setFromItems([Node([Leaf(1), Node([])]), Node([Leaf(1), Node([])]), Leaf(1)])
  [f"{c.distinct(colors)}", f"{getOr(c.mapLookup(Red(), table), 0)}", f"{c.containsKey(Custom(1, "x"), table)}", f"{getOr(c.mapLookup(["a", "b"], paths), 0)}", f"{length(trees)}", f"{table = c.mapFromEntries([(Green(), 2), (Red(), 3)])}"]
"#;

#[test]
fn keys_work_the_same_in_a_native_build() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("main.tes"), PROGRAM).unwrap();
    fs::write(dir.join("input"), "7").unwrap();
    let expected = r#"⟨result: ["[Red(), Green(), Custom(7, \"a\"), Custom(7, \"b\")]", "3", "false", "7", "2", "true"]⟩"#;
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
fn a_part_that_is_not_a_key_is_refused_at_any_depth() {
    let dir = tempfile::tempdir().unwrap();
    for types in [
        "type K ← A(F64) | B",
        "type K ← A(Option Int)",
        "type Inner ← I(Seq F64)\ntype K ← A(Inner)",
        "type K ← A(Secret String)",
        "type K ← A(Seq K) | B(Map Int Int)",
        "type Inner ← I(F64)\ntype Holder ← H(Set Inner)\ntype K ← A(Holder)",
    ] {
        let source = format!("{types}\n\nmain(x: Set K, y: Seq K) → Int ← length(y)\n");
        fs::write(dir.path().join("main.tes"), source).unwrap();
        let (passed, text) = tessera(dir.path(), &["check", "main.tes", "--no-lean"]);
        assert!(
            !passed && text.contains("not a hashable key"),
            "{types}: {text}"
        );
    }
}
