//! Literals and loop states that take their type from the code around them,
//! and `getOr` and `reverse` on every value they accept.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

const CASES: [(&str, &str); 3] = [
    (
        r#"[[3, 9, 4], ["12", "x"]]"#,
        "⟨result: ([1, 2, 3, 9, 4, 9], [4, 10, 5], 9, 18, (4, 3), -1, 9, 4, [12, -1], [4, 9, 3], [\"x\", \"12\"], (3, 16, 3, 21, 9))⟩",
    ),
    (
        r#"[[2, 101], []]"#,
        "⟨result: ([1, 2, 2, 101, 9], [3, 102], 101, 202, (101, 2), -1, 101, 0, [], [101, 2], [], (1, 103, 2, 14, 4))⟩",
    ),
    (
        r#"[[], ["5"]]"#,
        "⟨result: ([1, 2, 9], [7, 8], 0, 0, (0, 0), 0, 0, 0, [5], [], [\"5\"], (0, 0, 0, 0, 0))⟩",
    ),
];

fn cli(command: &str, path: &Path, extra: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(path)
        .args(extra)
        .output()
        .unwrap();
    let success = output.status.success();
    let text = if success {
        output.stdout
    } else {
        output.stderr
    };
    (success, String::from_utf8(text).unwrap().trim().to_owned())
}

#[test]
fn literals_and_loop_states_take_their_type_from_context() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, include_str!("fixtures/contextual.tes")).unwrap();
    for (input, expected) in CASES {
        let file = dir.path().join("input");
        fs::write(&file, input).unwrap();
        assert_eq!(
            cli("run", &entry, &[file.to_str().unwrap()]),
            (true, expected.to_owned())
        );
    }
}

#[test]
fn native_programs_agree_on_contextual_types() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, include_str!("fixtures/contextual.tes")).unwrap();
    for backend in builds::backends() {
        let program = dir.path().join(backend);
        let (built, message) = cli(
            "build",
            &entry,
            &["--backend", backend, "-o", program.to_str().unwrap()],
        );
        assert!(built, "{message}");
        for (input, expected) in CASES {
            let file = dir.path().join("input");
            fs::write(&file, input).unwrap();
            let output = Command::new(&program)
                .stdin(fs::File::open(&file).unwrap())
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(output.stdout).unwrap().trim(),
                expected,
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

#[test]
fn incomplete_states_still_report_real_mistakes() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    for (body, message) in [
        (
            "fold((best, x) ↦ Some(x + \"a\"), None(), xs)",
            "add needs numbers, got Int and String",
        ),
        (
            "fold((best, x) ↦ Some(best), None(), xs)",
            "the type of the fold state grows with every step",
        ),
        (
            "fold((best, x) ↦ x, None(), xs)",
            "fold state type must be invariant: seed has type Option Never, step returns Int",
        ),
        (
            "reverse(\"abc\")",
            "reverse expects a Seq or Vec, got String",
        ),
        (
            "getOr(Ok(1), \"a\")",
            "getOr expects a fallback compatible with Int, got String",
        ),
        (
            "if length(xs) > 1 then xs else [\"a\"]",
            "if needs a common arm type, got Seq Int and Seq String",
        ),
    ] {
        let source = format!("main(xs: Seq Int) → Int ←\n  found ← {body}\n  1\n");
        fs::write(&entry, source).unwrap();
        let (accepted, text) = cli("check", &entry, &["--no-lean"]);
        assert!(!accepted, "{body}");
        assert!(text.contains(message), "{body}: {text}");
    }
}

/// Programs that needed a helper to state the type of a list.
const LISTS: [(&str, &str); 9] = [
    (
        "main(u: Int) → Seq Int ← seq.append([9], if u = 3 then [u, u] else [u])\n",
        "[9, 3, 3]",
    ),
    (
        "after(xs: Seq Int, start: Seq Int) → Seq Int ← foldWhile((s, x) ↦ if x > 0 then Stop([x]) else Continue(s), start, xs)\nmain(u: Int) → Seq Int ← after([0, u], [])\n",
        "[3]",
    ),
    (
        "add(rows: Seq (Seq String), row: Seq String) → Seq (Seq String) ← seq.append(rows, [row])\nmain(u: Int) → Seq (Seq String) ← add([[\"a\"]], [\"b\", f\"{u}\"])\n",
        "[[\"a\"], [\"b\", \"3\"]]",
    ),
    (
        "main(u: Int) → Seq (Seq Int) ← seq.append([[1]], [[u, u]])\n",
        "[[1], [3, 3]]",
    ),
    (
        "join(xs: Seq Int, ys: Seq Int) → Seq Int ← seq.concat([slice(0, 1, xs), ys, [0]])\nmain(u: Int) → Seq Int ← join([u, 1], [7])\n",
        "[3, 7, 0]",
    ),
    (
        "count(xs: Seq Int) → Int ←\n  rows ← [[1], xs, [1, 2]]\n  length(rows) + length(rows[1])\nmain(u: Int) → Int ← count([u])\n",
        "4",
    ),
    (
        "main(u: Int) → Int ←\n  xs ← seq.append([u], [u, 1])\n  length(xs)\n",
        "3",
    ),
    (
        "type S ← ⟨a: Int ∥ b: Option ⟨n: Int ∥ xs: Seq Int⟩⟩\nfill(s: S) → S ← ⟨s ∥ b: Some(⟨n: 1 ∥ xs: []⟩)⟩\nmain(u: Int) → S ← fill(⟨a: u ∥ b: None()⟩)\n",
        "⟨a: 3 ∥ b: Some(⟨n: 1 ∥ xs: []⟩)⟩",
    ),
    // The record's own type is enough, without a declared result.
    (
        "type S ← ⟨a: Int ∥ xs: Seq Int⟩\nsize(s: S) → Int ←\n  cleared ← ⟨s ∥ xs: []⟩\n  length(cleared.xs) + s.a\nmain(u: Int) → Int ← size(⟨a: u ∥ xs: [1]⟩)\n",
        "3",
    ),
];

#[test]
fn list_literals_need_no_helper_to_state_their_type() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let input = dir.path().join("input");
    fs::write(&input, "3").unwrap();
    for (index, (source, expected)) in LISTS.into_iter().enumerate() {
        fs::write(&entry, format!("use std.seq as seq\n{source}")).unwrap();
        let expected = format!("⟨result: {expected}⟩");
        assert_eq!(
            cli("run", &entry, &[input.to_str().unwrap()]),
            (true, expected.clone()),
            "{source}"
        );
        for backend in builds::backends() {
            let program = dir.path().join(format!("{backend}-{index}"));
            let (built, message) = cli(
                "build",
                &entry,
                &["--backend", backend, "-o", program.to_str().unwrap()],
            );
            assert!(built, "{source}: {message}");
            let output = Command::new(&program)
                .stdin(fs::File::open(&input).unwrap())
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(output.stdout).unwrap().trim(),
                expected,
                "{source}"
            );
        }
    }
}

#[test]
fn literal_rows_of_different_lengths_are_still_a_mistake() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(u: Int) → Int ←\n  rows ← [[1], [2, u]]\n  length(rows)\n",
    )
    .unwrap();
    let (accepted, text) = cli("check", &entry, &["--no-lean"]);
    assert!(!accepted && text.contains("ragged array literal"), "{text}");
}

/// A state that starts with a list literal, whose length the step changes.
#[test]
fn a_starting_state_can_hold_a_list_literal() {
    let append = "use std.seq as seq\nuse std.collections as c\n";
    for (body, expected) in [
        (
            "main(xs: Seq Int) → Seq Int ← fold((s, x) ↦ ⟨s ∥ ys: [x, x]⟩, ⟨n: 0 ∥ ys: [1]⟩, xs).ys",
            "[6, 6]",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← fold((s, x) ↦ ⟨s ∥ ys: seq.append(s.ys, [x])⟩, ⟨n: 0 ∥ ys: []⟩, xs).ys",
            "[5, 6]",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← fold((s, x) ↦ ⟨s ∥ ys: [x]⟩, ⟨n: 0 ∥ ys: []⟩, xs).ys",
            "[6]",
        ),
        (
            "main(xs: Seq Int) → Option Int ← fold((s, x) ↦ ⟨s ∥ best: Some(x)⟩, ⟨n: 0 ∥ best: None()⟩, xs).best",
            "Some(6)",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← fold((s, x) ↦ (seq.append(s.0, [x]), s.1 + 1), ([9], 0), xs).0",
            "[9, 5, 6]",
        ),
        (
            "main(xs: Seq Int) → Seq (Seq Int) ← fold((s, x) ↦ (seq.append(s.0, [[x, x]]), 1), ([[9]], 0), xs).0",
            "[[9], [5, 5], [6, 6]]",
        ),
        // Both loops change their state, and the inner one starts from the outer.
        (
            "main(xs: Seq Int) → Seq Int ← fold((s, x) ↦ ⟨ys: fold((t, y) ↦ (seq.append(t.0, [y]), 0), (s.ys, 0), [x]).0⟩, ⟨ys: [9]⟩, xs).ys",
            "[9, 5, 6]",
        ),
        (
            "main(xs: Seq Int) → Result (Seq Int) Int ←\n  s ← tryFold((s, x) ↦ if x < 0 then Err(x) else Ok(⟨ys: seq.append(s.ys, [x])⟩), ⟨ys: [9]⟩, xs)?\n  Ok(s.ys)",
            "Ok([9, 5, 6])",
        ),
        (
            "main(xs: Seq Int) → Seq (Seq Int) ← scan((s, x) ↦ (seq.append(s.0, [x]), 0), ([], 0), xs) → map(s ↦ s.0)",
            "[[5], [5, 6]]",
        ),
        // A length that does not change is still a `Vec`.
        (
            "main(xs: Seq Int) → Int ← fold((s, x) ↦ (s.0 + [x, 1], 0), ([0, 0], 0), xs).0 → sum",
            "13",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← getOr(c.mapLookup(1, c.mapFromEntries([(3, xs)])), [])",
            "[]",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← getOr(c.mapLookup(1, c.mapInsert(1, [7], c.mapFromEntries([(3, xs)]))), [0])",
            "[7]",
        ),
        ("main(xs: Seq Int) → Int ← length([]) + length(xs)", "2"),
        // `[]` and a `Vec` meet as a `Seq`.
        (
            "main(xs: Seq Int) → Int ←\n  ys ← if length(xs) > 5 then [] else [xs[0], 1]\n  length(ys)",
            "2",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← fold(seq.append, [], map(x ↦ [x, 1], xs))",
            "[5, 1, 6, 1]",
        ),
        (
            "main(xs: Seq Int) → Int ← if [] = [xs[0]] then 1 else 0",
            "0",
        ),
    ] {
        same_result(
            &format!("{append}{body}\n"),
            "[[5, 6]]",
            &format!("⟨result: {expected}⟩"),
        );
    }
}

#[test]
fn a_literal_state_still_reports_real_mistakes() {
    for (body, message) in [
        (
            "fold((s, x) ↦ (s.0, x + \"a\"), ([1], 0), xs).1",
            "add needs numbers, got Int and String",
        ),
        (
            "fold((s, x) ↦ (s.0 + [x, 1], 0), ([0], 0), xs).1",
            "Vec Int 1",
        ),
        (
            "fold((s, x) ↦ ⟨ys: \"a\"⟩, ⟨ys: [0]⟩, xs).ys → length",
            "Vec Int 1",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("main.tes");
        fs::write(&entry, format!("main(xs: Seq Int) → Int ← {body}\n")).unwrap();
        let (accepted, text) = cli("check", &entry, &["--no-lean"]);
        assert!(!accepted && text.contains(message), "{body}: {text}");
    }
}

fn same_result(source: &str, input: &str, expected: &str) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    fs::write(&entry, source).unwrap();
    fs::write(&file, input).unwrap();
    let ran = cli("run", &entry, &[file.to_str().unwrap()]);
    assert_eq!(ran, (true, expected.to_owned()), "{source}");
    for backend in builds::backends() {
        let program = dir.path().join(backend);
        let (built, message) = cli(
            "build",
            &entry,
            &["--backend", backend, "-o", program.to_str().unwrap()],
        );
        assert!(built, "{source}: {message}");
        let output = Command::new(&program)
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        let found = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert_eq!(found.trim(), expected, "{source}");
    }
}
