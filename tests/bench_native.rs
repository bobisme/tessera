//! `tessera bench` with the backends that `tessera build` uses (bn-194k).
#![cfg(all(
    feature = "native-images",
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

use std::{fs, path::Path, process::Command};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    // Nothing here may need rustc, a linker or any other tool.
    let empty = dir.join("no-tools");
    fs::create_dir_all(&empty).unwrap();
    command.current_dir(dir).args(args).env("PATH", empty);
    command
}

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = command(dir, args).output().unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text)
}

fn bench(dir: &Path, more: &[&str]) -> (bool, String) {
    tessera(dir, &[&["bench", "x.tes", "--rounds", "6"], more].concat())
}

/// LLVM too, where its helper is.
fn backends(dir: &Path) -> Vec<&'static str> {
    fs::write(dir.join("x.tes"), "bench \"a\"\n  x ← 1\n  x + 1\n").unwrap();
    let (built, text) = bench(dir, &["--release"]);
    assert!(built || text.contains("no tessera-llvm"), "{text}");
    let required = std::env::var_os("TESSERA_REQUIRE_LLVM").is_some();
    assert!(built || !required, "{text}");
    if built {
        vec!["cranelift", "llvm"]
    } else {
        vec!["cranelift"]
    }
}

/// `at` fails with the value that it gets, so a run shows what was computed.
const HELPERS: &str = r#"use std.seq
use std.text (words)

type Shape ← Circle(Int) | Named(String, Seq Int) | Empty

type Tree ← Leaf | Node(Tree, Int, Tree)

at(n: Int) → Int ← [0][n]

many(n: Int) → Seq Int ← fold((xs, i) ↦ seq.append(xs, [i]), [], [1,2,3,4,5,6,7,8,9,n])

area(s: Shape) → Int ←
  match s
    Circle(r) → r × r
    Named(n, xs) → length(n) + sum(xs)
    Empty → 0

root(t: Tree) → Int ←
  match t
    Leaf → 0
    Node(l, v, r) → v

size(o: Option String) → Int ←
  match o
    Some(t) → length(t)
    None → 50

dot(a: Vec Int n, b: Vec Int n) → Int ← sum(a × b)

scaled(a: Matrix Int m n) → Matrix Int m n ← a + a

half(n: Int) → Int
  spec
    requires n > 1
    ensures result < n
  ← quotient(n, 2)

parts(xs: Seq Int) → Int ← sum(map(x ↦ quotient(100, x), xs))
"#;

/// The message, then the body. Benches with other last lines end by themselves.
const KINDS: &[(&str, &str)] = &[
    ("index 148 is", "xs ← many(100)\n  k ← 3\n  at(sum(xs) + k)"),
    (
        "index 14 is",
        "t ← \"hello wörld\"\n  u ← \"abc\"\n  at(length(f\"{t}{u}\"))",
    ),
    (
        "index 11 is",
        "r ← ⟨a: 5 ∥ b: \"text\" ∥ c: [1.5, 2.5]⟩\n  at(r.a + length(r.b) + length(r.c))",
    ),
    (
        "index 11 is",
        "p ← (many(3), \"x\", true)\n  at(length(p.0) + length(p.1))",
    ),
    (
        "index 58 is",
        "s ← Named(\"abc\", [1, 2, 3])\n  c ← Circle(7)\n  e ← Empty\n  at(area(s) + area(c) + area(e))",
    ),
    (
        "index 5 is",
        "t ← Node(Node(Leaf, 4, Leaf), 5, Leaf)\n  at(root(t))",
    ),
    (
        "index 22 is",
        "xs ← [[\"a\", \"bc\"], [\"def\"]]\n  at(length(xs) × 10 + length(xs[0]))",
    ),
    (
        "index 54 is",
        "o ← Some(\"abcd\")\n  n ← if length(\"ab\") = 2 then None else o\n  at(size(o) + size(n))",
    ),
    (
        "index 32 is",
        "a ← [1, 2, 3]\n  b ← [4, 5, 6]\n  at(dot(a, b))",
    ),
    (
        "index 28 is",
        "m ← [[1, 2], [3, 4]]\n  s ← scaled(m)\n  at(sum(scaled(s)[1]))",
    ),
    (
        "index 9 is",
        "b ← length(\"a\") = 1\n  f ← 2.5\n  at(if b and f > 1.0 then 9 else 8)",
    ),
    ("index 6 is", "b ← encodeUtf8(\"héllo\")\n  at(length(b))"),
    ("index 9 is", "t ← frequencies(many(9))\n  at(length(t))"),
    (
        "index 141 is",
        "k ← 3\n  f ← x ↦ x × k\n  xs ← many(2)\n  at(sum(map(f, xs)))",
    ),
    // The same value twice, a line that nothing uses, and no line at all.
    (
        "index 59 is",
        "a ← many(4)\n  b ← a\n  at(length(a) + sum(b))",
    ),
    (
        "index 10 is",
        "a ← many(4)\n  b ← length(a)\n  c ← \"unused\"\n  at(b)",
    ),
    ("index 41 is", "at(41)"),
    // Failures of both functions, whose sites are numbered together.
    ("index 10 is", "a ← many(4)\n  b ← at(length(a))\n  b + 1"),
    ("precondition was false", "n ← 1\n  at(half(n))"),
    (
        "division by zero",
        "a ← many(20)\n  b ← many(0)\n  parts(a) + parts(a) + parts(b)",
    ),
];

#[test]
fn inputs_of_every_kind_reach_the_measured_line() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let backends = backends(dir);
    let mut source = HELPERS.to_owned();
    for (at, (_, body)) in KINDS.iter().enumerate() {
        source += &format!("\nbench \"kind {at}.\"\n  {body}\n");
    }
    fs::write(dir.join("x.tes"), source).unwrap();
    for backend in backends {
        for (at, (message, body)) in KINDS.iter().enumerate() {
            let only = format!("kind {at}.");
            let (ok, text) = bench(dir, &["--only", &only, "--backend", backend]);
            assert!(!ok && text.contains(message), "{backend} {body}: {text}");
            assert!(text.contains(&format!("bench \"{only}\"")), "{text}");
        }
    }
}

/// Counts the blocks that a program has not freed when it ends.
const COUNTER: &str = r#"#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
static long live;
#define REAL(name) __typeof__(&name) real = (__typeof__(&name))dlsym(RTLD_NEXT, #name)
void *malloc(size_t n) { REAL(malloc); void *p = real(n); live += p != 0; return p; }
void *calloc(size_t n, size_t m) { REAL(calloc); void *p = real(n, m); live += p != 0; return p; }
void *realloc(void *q, size_t n) { REAL(realloc); void *p = real(q, n); live += !q && p; return p; }
void *aligned_alloc(size_t a, size_t n) { REAL(aligned_alloc); void *p = real(a, n); live += p != 0; return p; }
int posix_memalign(void **p, size_t a, size_t n) { REAL(posix_memalign); int e = real(p, a, n); live += !e; return e; }
void free(void *p) { REAL(free); live -= p != 0; real(p); }
__attribute__((destructor)) static void say(void) { fprintf(stderr, "live %ld\n", live); }
"#;

/// How often the program is called does not matter: it ends with as many blocks
/// as one whose result is a number.
#[test]
fn every_input_and_result_is_freed() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let backends = backends(dir);
    fs::write(dir.join("counter.c"), COUNTER).unwrap();
    let mut cc = Command::new("cc");
    cc.current_dir(dir).args([
        "-shared",
        "-fPIC",
        "-O1",
        "counter.c",
        "-o",
        "counter.so",
        "-ldl",
    ]);
    assert!(cc.status().unwrap().success());
    let results = [
        "length(xs)",
        "xs",
        "seq.append(xs, xs)",
        "f\"{length(xs)}, {t}\"",
        "map(x ↦ f\"{x}\", xs)",
        "Some((xs, t, map(x ↦ [x], xs)))",
        "encodeUtf8(t)",
        "Named(t, xs)",
        "Node(Node(Leaf, 4, Leaf), length(xs), Leaf)",
    ];
    let mut source = HELPERS.to_owned();
    for (at, result) in results.iter().enumerate() {
        let inputs = "xs ← many(12)\n  t ← f\"a text of {length(xs)}\"";
        source += &format!("\nbench \"result {at}\"\n  {inputs}\n  {result}\n");
    }
    fs::write(dir.join("x.tes"), source).unwrap();
    for backend in backends {
        let (ok, text) = bench(dir, &["--backend", backend, "--save", backend]);
        assert!(ok, "{text}");
        let live = (0..results.len()).map(|at| {
            let mut program = Command::new(dir.join(format!(".tessera/bench/{backend}/{at}")));
            let program = program.env("LD_PRELOAD", dir.join("counter.so"));
            let output = program.output().unwrap();
            assert!(output.status.success(), "{output:?}");
            let said = String::from_utf8(output.stderr).unwrap();
            let live = said.trim().strip_prefix("live ").expect("a count");
            live.parse::<i64>().unwrap()
        });
        let live: Vec<_> = live.collect();
        let kept = live
            .iter()
            .zip(results)
            .filter(|(count, _)| **count != live[0]);
        assert_eq!(kept.count(), 0, "{backend}: {live:?} for {results:?}");
    }
}

const PLAIN: &str = "f(x: Int) → Int ← x + 1\n\nbench \"add\"\n  x ← 1\n  f(x)\n";

fn package(dir: &Path, backend: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let build = match backend {
        "" => String::new(),
        name => format!("\n[build]\nbackend = \"{name}\"\n"),
    };
    let manifest = format!("[package]\nname = \"p\"\nversion = \"0.1.0\"\n{build}");
    fs::write(dir.join("tessera.toml"), manifest).unwrap();
    fs::write(dir.join("src/main.tes"), PLAIN).unwrap();
}

/// Such a program has another launcher. The text of a failure is in its memory,
/// so the report does not have it.
#[test]
fn regular_expressions_are_timed() {
    const SEARCH: &str = r#"use std.regex (matches)

hit(t: String, p: String) → Bool ← matches(t, p)

main(t: String) → Bool ← hit(t, "a")

bench "search"
  t ← "some text a1"
  hit(t, "PATTERN")
"#;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (pattern, good, shown) in [
        ("[a-z]+[0-9]", true, "bench \"search\""),
        ("a(", false, "invalid regular expression"),
    ] {
        fs::write(dir.join("x.tes"), SEARCH.replace("PATTERN", pattern)).unwrap();
        let (ok, text) = bench(dir, &[]);
        assert!(ok == good && text.contains(shown), "{text}");
    }
}

/// The same rules as `tests/build_backend.rs`.
#[test]
fn the_backend_is_the_one_of_a_build() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let used = |args: &[&str]| {
        let (ok, text) = tessera(dir, &[&["bench", "--rounds", "6", "--json"], args].concat());
        if ok {
            let report: serde_json::Value = serde_json::from_str(&text).unwrap();
            return report["backend"].as_str().unwrap().to_owned();
        }
        // No rustc is on the path.
        assert!(text.contains("rustc: No such file"), "{text}");
        "rust".into()
    };
    package(dir, "");
    assert_eq!(used(&[]), "cranelift");
    assert_eq!(used(&["--backend", "rust"]), "rust");
    package(dir, "rust");
    assert_eq!(used(&[]), "rust");
    assert_eq!(used(&["--backend", "cranelift"]), "cranelift");
    for (args, message) in [
        (
            &["--release", "--backend", "rust"][..],
            "--release builds with LLVM and cannot be combined with --backend rust",
        ),
        (&["--backend", "gcc"], "unknown build backend \"gcc\""),
        (&["--linker", "mold"], "usage: tessera bench [PATH]"),
    ] {
        let (ok, text) = tessera(dir, &[&["bench"], args].concat());
        assert!(!ok && text.contains(message), "{args:?}: {text}");
    }
}

#[test]
fn a_baseline_of_another_backend_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("x.tes"), PLAIN).unwrap();
    let (ok, text) = bench(dir, &["--save", "old"]);
    assert!(ok && text.contains("\nCranelift, 6 rounds."), "{text}");
    let (ok, text) = bench(dir, &["--against", "old"]);
    assert!(ok && !text.contains("built with"), "{text}");

    let index = dir.join(".tessera/bench/old/index.json");
    let saved = fs::read_to_string(&index).unwrap();
    let with = |backend: Option<&str>| {
        let mut index: serde_json::Value = serde_json::from_str(&saved).unwrap();
        let entry = index[0].as_object_mut().unwrap();
        assert_eq!(entry.remove("backend").unwrap(), "cranelift");
        entry.extend(backend.map(|name| ("backend".into(), name.into())));
        index.to_string()
    };
    // Baselines from before the field are Rust's.
    for (backend, shown) in [
        (None, "Rust"),
        (Some("rust"), "Rust"),
        (Some("llvm"), "LLVM"),
    ] {
        fs::write(&index, with(backend)).unwrap();
        let (ok, text) = bench(dir, &["--against", "old"]);
        assert!(
            ok && text.contains(&format!(" ns with {shown}\n")),
            "{text}"
        );
        let whole = format!("old was built with {shown}, this with Cranelift: the difference");
        assert!(text.contains(&whole), "{text}");
        assert_eq!(
            text.contains("its own copy of the inputs"),
            shown == "Rust",
            "{text}"
        );
        let (ok, text) = bench(dir, &["--against", "old", "--json"]);
        assert!(ok, "{text}");
        let report: serde_json::Value = serde_json::from_str(&text).unwrap();
        let old = &report["benchmarks"][0]["baseline"];
        assert_eq!(old["backend"], shown.to_lowercase(), "{text}");
    }
}

#[test]
fn a_refused_bench_stops_the_run_and_says_what_else_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    // No backend has `parMap` yet (bn-w2z85), so Rust is no way out there.
    let curve = "bench \"curve\"\n  n ← 12\n  length(parMap(x ↦ x + n, [1, 2]))\n";
    // Only Rust calls a helper that uses `map` (bn-1xv0o).
    let matrix = "twice(a: Vec Int n) → Vec Int n ← map(x ↦ x + x, a)\n\nbench \"matrix\"\n  m ← scaled([[1, 2], [3, 4]])\n  twice(m[0])\n";
    for (bench_source, refusal) in [
        (
            curve,
            "x.tes:12: src/x::bench \"curve\": native builds do not support the operation 'parMap'. To leave it out, choose others with --only TITLE\n",
        ),
        (
            matrix,
            "bench \"matrix\": native builds cannot call a helper that uses 'map' yet (bn-1xv0o). To leave it out, choose others with --only TITLE. To time it with Rust, which needs rustc: tessera bench x.tes --backend rust\n",
        ),
    ] {
        let source = format!(
            "\n{PLAIN}\nscaled(a: Matrix Int m n) → Matrix Int m n ← a + a\n\n{bench_source}"
        );
        fs::write(dir.join("x.tes"), source).unwrap();
        let (ok, text) = bench(dir, &["--save", "none"]);
        assert!(!ok && !dir.join(".tessera").exists(), "{text}");
        assert!(text.contains(refusal), "{text}");
        let (ok, text) = bench(dir, &["--only", "add"]);
        assert!(ok, "{text}");
    }
}

/// `add(2, 3)` is worked out by the compiler, so only the call is left.
#[test]
fn a_bench_that_leaves_nothing_to_time_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("x.tes"), "bench \"sum\"\n  2 + 3\n").unwrap();
    let report = |value: &str| value.contains("too fast to measure: bind its inputs above");
    let (ok, text) = bench(dir, &[]);
    assert!(ok, "{text}");
    // A slow or busy machine can need longer for the call.
    let shown = text.lines().nth(1).unwrap().trim();
    let ns: f64 = shown.split(' ').next().unwrap().parse().unwrap();
    // What is shown as 3.00 may have been a little less.
    if shown.contains(" ns ") && ns == 3.0 {
        return;
    }
    assert_eq!(report(&text), shown.contains(" ns ") && ns < 3.0, "{text}");
}
