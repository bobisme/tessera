//! The length of a list that is only counted (bn-10a7h). Each program runs as it is
//! and with `--no-data-opt`, which makes the list, and as a native program.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, each};
use std::process::Command;

const HEAD: &str = "use std.collections as c
type State ← ⟨names: Map Int String ∥ ids: Set Int ∥ more: Option (Map Int Int)⟩
size(all: Seq (Int, String)) → Int ← length(all)
more(m: Option (Map Int Int)) → Int ← match m
  Some(m) → 100 × length(c.valuesOf(m))
  None → 7000
inside(s: State) → Int ← length(mapEntries(s.names)) + 10 × length(setItems(s.ids)) + more(s.more)
";

/// The result for a map and a set of `n` entries, and whether the list goes away.
const CASES: &[(&str, bool, &str)] = &[
    ("entries", true, "length(mapEntries(m))"),
    ("items", true, "length(setItems(s))"),
    ("keys", true, "length(c.keysOf(m))"),
    ("values", true, "length(c.valuesOf(m))"),
    ("own_keys", true, "length(map(((k, _)) ↦ k, mapEntries(m)))"),
    ("helper", true, "size(mapEntries(m))"),
    (
        "record",
        true,
        "inside(⟨names: m ∥ ids: s ∥ more: None()⟩) + inside(⟨names: m ∥ ids: s ∥ more: Some(mapFromEntries([(1, 2), (n, 3)]))⟩)",
    ),
    (
        "loop",
        true,
        "fold((t, k) ↦ t + length(mapEntries(m)) + length(setItems(s)) + k, 0, 0..<n)",
    ),
    (
        "growing",
        true,
        "fold(((x, t), k) ↦ (mapInsert(k - 3, \"y\", x), t + length(mapEntries(x))), (m, 0), 0..<n).1",
    ),
    // The list is older than the update that takes the map over.
    (
        "older",
        true,
        "fold(((x, t), k) ↦ (all ↦ (mapInsert(k + n, \"y\", x), t + k × length(all)))(mapEntries(x)), (m, 0), 0..<n).1",
    ),
    (
        "arrays",
        true,
        "length(mapEntries(mapFromEntries(map(k ↦ (k, [k, k, k]), 0..<n))))",
    ),
    (
        "wide_keys",
        true,
        "length(c.keysOf(mapFromEntries(map(k ↦ ((k, f\"{k}\"), k), 0..<n))))",
    ),
    // Nothing says what the items are.
    (
        "undecided",
        true,
        "n + length(setItems(setFromItems([]))) + length(c.keysOf(mapFromEntries([])))",
    ),
    (
        "undecided_values",
        true,
        "n + length(mapEntries(mapFromEntries([]))) + length(map(((k, _)) ↦ k, mapEntries(mapFromEntries([]))))",
    ),
    // Something else needs the items, or a turn can fail.
    (
        "used",
        false,
        "(all ↦ length(all) + sum(map(((k, _)) ↦ k, all)))(mapEntries(m))",
    ),
    ("filtered", false, "length(filter(k ↦ k > 1, setItems(s)))"),
    (
        "failing",
        false,
        "length(map(k ↦ quotient(6, k - 2), setItems(s)))",
    ),
];

fn source(body: &str) -> String {
    format!(
        "{HEAD}main(n: Int) → Int ←
  m : Map Int String ← mapFromEntries(map(k ↦ (k, f\"a name that is longer than an inline text: {{k}}\"), 0..<n))
  s : Set Int ← setFromItems(0..<n)
  {body}
"
    )
}

#[test]
fn counting_gives_what_the_list_gave() {
    let packaged = Packaged::new();
    let inputs = ["[0]", "[1]", "[2]", "[5]", "[70]"];
    each(CASES, |&(name, counted, body)| {
        let program = packaged.program(name, &source(body));
        let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
        let tessera = |command: &str, options: &[&str], input: &str| {
            let mut tessera = Command::new(env!("CARGO_BIN_EXE_tessera"));
            tessera.arg(command).arg(&program.source).args(options);
            call(&mut tessera, input)
        };
        for (input, run) in inputs.iter().zip(&runs) {
            let long = tessera("run", &["-", "--json", "--no-data-opt"], input);
            assert_eq!(*run, long, "{name} {input}");
            // The list is there for whoever looks at each step.
            let shown = tessera("inspect", &["-"], input);
            assert_eq!(shown.status, run.status, "{name} {input}");
        }
        assert_eq!(runs[0].status.success(), true, "{name}: {:?}", runs[0]);
        assert_eq!(runs[4].status.success(), name != "failing", "{name}");
        let plan = String::from_utf8(tessera("plan", &["--explain"], "").stdout).unwrap();
        assert_eq!(plan.contains("[only counted"), counted, "{name}\n{plan}");
    });
}

/// A journal saves the list by its type if a wait comes before the count.
#[test]
fn a_durable_workflow_saves_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let source = "use std.time (sleep, nanoseconds)
main(n: Int) → Int ←
  entries ← mapEntries(mapFromEntries(map(k ↦ (k, k), 0..<n)))
  items ← setItems(setFromItems(0..<n))
  wait ← sleep(nanoseconds(5))
  length(entries) + 10 × length(items)
";
    std::fs::write(&file, source).unwrap();
    let program = dir.path().join("count");
    let mut build = Command::new(env!("CARGO_BIN_EXE_tessera"));
    build.arg("build").arg(&file).arg("-o").arg(&program);
    build.args(["--profile", "durable", "--workflow", "count"]);
    let built = call(build.args(["--schema-version", "1"]), "");
    assert!(built.status.success(), "{built:?}");
    let run = |option: &str, input: &str| {
        let mut run = Command::new(&program);
        run.current_dir(&dir).arg("--journal=count.db").arg(option);
        call(&mut run, input)
    };
    let created = run("--create", "");
    assert!(created.status.success(), "{created:?}");
    let done = run("--start=one", "7");
    assert_eq!(done.stdout, "⟨result: 77⟩\n".as_bytes(), "{done:?}");
}
