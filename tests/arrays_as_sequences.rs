//! A Vec is a list whose length is known, so it works wherever a Seq does.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

fn cli(command: &str, entry: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(entry)
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8(text).unwrap().trim().into(),
    )
}

/// Each program, its input and its result.
const PROGRAMS: [(&str, &str, &str); 17] = [
    (
        "g(xs: Seq Int) → Int ← length(xs)\nh(v: Vec Int 2) → Int ← g(v) + sum(v)\nmain(u: Int) → Int ← h([u, 1])\n",
        "3",
        "6",
    ),
    (
        "g(xs: Seq Int) → Int ← fold((s, x) ↦ s * 10 + x, 0, xs)\nh(v: Vec Int 3) → Int ← g(v)\nmain(u: Int) → Int ← h([u, 1, 2])\n",
        "3",
        "312",
    ),
    (
        "h(v: Vec Int 2) → Seq Int ← v\nmain(u: Int) → Seq Int ← h([u, 1])\n",
        "3",
        "[3, 1]",
    ),
    (
        "g(xs: Seq F64) → F64 ← sum(xs)\nh(v: Vec F64 2) → F64 ← g(v)\nmain(u: Int) → F64 ← h([0.5, 1.5])\n",
        "3",
        "2",
    ),
    (
        "g(xs: Seq Bool) → Int ← sum(map(b ↦ if b then 1 else 0, xs))\nh(v: Vec Bool 2) → Int ← g(v)\nmain(u: Int) → Int ← h([u = 3, false])\n",
        "3",
        "1",
    ),
    (
        "use std.seq\nh(v: Vec Int 2) → Seq Int ← seq.append(v, [7])\nmain(u: Int) → Seq Int ← h([u, 1])\n",
        "3",
        "[3, 1, 7]",
    ),
    (
        "g(rows: Seq (Seq Int)) → Int ← length(rows) * 10 + rows[1][0]\nh(m: Matrix Int 2 2) → Int ← g(m)\nmain(u: Int) → Int ← h([[1, 2], [u, 4]])\n",
        "3",
        "23",
    ),
    (
        "g(rows: Seq (Vec Int 2)) → Int ← sum(rows[1])\nh(m: Matrix Int 2 2) → Int ← g(m)\nmain(u: Int) → Int ← h([[1, 2], [u, 4]])\n",
        "3",
        "7",
    ),
    (
        "g(o: Option (Seq Int)) → Int ←\n  match o\n    Some(xs) → length(xs)\n    None → 0\nh(v: Vec Int 2) → Int ← g(Some(v))\nmain(u: Int) → Int ← h([u, 1])\n",
        "3",
        "2",
    ),
    (
        "g(r: ⟨n: Int ∥ xs: Seq Int⟩) → Int ← length(r.xs) + r.n\nh(v: Vec Int 2) → Int ← g(⟨n: 1 ∥ xs: v⟩)\nmain(u: Int) → Int ← h([u, 1])\n",
        "3",
        "3",
    ),
    (
        "type S ← ⟨a: Int ∥ xs: Seq Int⟩\nh(s: S, v: Vec Int 2) → S ← ⟨s ∥ xs: v⟩\nmain(u: Int) → S ← h(⟨a: 1 ∥ xs: []⟩, [u, 1])\n",
        "3",
        "⟨a: 1 ∥ xs: [3, 1]⟩",
    ),
    (
        "h(v: Vec Int 2, xs: Seq Int) → Int ← length(if v[0] = 3 then v else xs)\nmain(u: Int) → Int ← h([u, 1], [])\n",
        "3",
        "2",
    ),
    (
        "h(v: Vec Int 2, xs: Seq Int) → Seq Int ←\n  match v[0]\n    _ if v[0] = 3 → v\n    _ → xs\nmain(u: Int) → Seq Int ← h([u, 1], [])\n",
        "3",
        "[3, 1]",
    ),
    (
        "h(v: Vec Int 2, xs: Seq Int) → Bool ← v = xs\nmain(u: Int) → Bool ← h([u, 1], [3, 1])\n",
        "3",
        "true",
    ),
    (
        "h(v: Vec Int 2, xs: Seq Int) → Bool ← xs = v\nmain(u: Int) → Bool ← h([u, 1], [3])\n",
        "3",
        "false",
    ),
    (
        "g(xs: Seq Int) → Int ← length(xs)\nmain(v: Vec Int 1) → Int ← g(v)\n",
        "[[3]]",
        "1",
    ),
    (
        "type T ← A(Seq Int)\nh(v: Vec Int 2) → Int ←\n  match A(v)\n    A(xs) → length(xs)\nmain(u: Int) → Int ← h([u, 1])\n",
        "3",
        "2",
    ),
];

#[test]
fn an_array_is_read_as_a_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let input = dir.path().join("input");
    for (index, (source, value, expected)) in PROGRAMS.into_iter().enumerate() {
        fs::write(&entry, source).unwrap();
        fs::write(&input, value).unwrap();
        let expected = format!("⟨result: {expected}⟩");
        let found = cli("run", &entry, &[input.to_str().unwrap()]);
        assert_eq!(found, (true, expected.clone()), "{source}");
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
            let text = String::from_utf8(output.stdout).unwrap();
            assert_eq!(text.trim(), expected, "{source}");
        }
    }
}

#[test]
fn a_sequence_is_not_read_as_an_array() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    for (source, message) in [
        (
            "g(v: Vec Int 2) → Int ← sum(v)\nh(xs: Seq Int) → Int ← g(xs)\nmain(u: Int) → Int ← h([u, 1])\n",
            "got Seq Int",
        ),
        (
            "g(xs: Seq String) → Int ← length(xs)\nh(v: Vec Int 2) → Int ← g(v)\nmain(u: Int) → Int ← h([u, 1])\n",
            "expected Seq String, got Vec Int 2",
        ),
    ] {
        fs::write(&entry, source).unwrap();
        let (accepted, text) = cli("check", &entry, &["--no-lean"]);
        assert!(!accepted && text.contains(message), "{text}");
    }
}
