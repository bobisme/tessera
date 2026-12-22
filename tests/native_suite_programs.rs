//! The programs of the array, collection and record suites, as packaged
//! Cranelift and LLVM executables. The interpreter is the reference: status,
//! output and diagnostics must be equal, under a checking allocator. A program
//! that native builds refuse is pinned here with its bone, so that it cannot
//! pass for coverage and goes stale when it is lowered.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/differential.rs"]
#[allow(dead_code)]
mod differential;
#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

use serde_json::Value;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const HEAP_CHECK: &str = "/usr/lib/libc_malloc_debug.so";
const NATIVE: [&str; 2] = ["cranelift", "llvm"];

fn call(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert_eq!(error.kind(), ErrorKind::BrokenPipe, "{error}");
    }
    child.wait_with_output().unwrap()
}

fn diagnostic(output: &Output) -> Value {
    serde_json::from_slice(&output.stderr)
        .unwrap_or_else(|error| panic!("no JSON diagnostic: {error}\n{output:?}"))
}

struct Packaged {
    dir: tempfile::TempDir,
}

struct Program<'a> {
    name: &'a str,
    source: PathBuf,
    /// The entry to build when the source has no `main`.
    only: Option<&'a str>,
}

impl Program<'_> {
    fn select(&self, command: &mut Command) {
        if let Some(entry) = self.only {
            command.args(["--only", entry]);
        }
    }
}

impl Packaged {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        fs::create_dir(&runtime).unwrap();
        let core =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
        let requirement = distribution::build_shared(&runtime, &core, "cc").unwrap();
        fs::write(dir.path().join("requirement.json"), requirement).unwrap();
        Self { dir }
    }

    fn build(&self, program: &Program<'_>, backend: &str) -> (Output, PathBuf) {
        let root = self.dir.path();
        let binary = root.join(format!("{}-{backend}", program.name));
        let mut command = Command::new(TESSERA);
        command.arg("build").arg(&program.source).arg("--json");
        program.select(&mut command);
        command.args(["--backend", backend, "-o"]).arg(&binary);
        if backend != "rust" {
            command.arg("--runtime-dir").arg(root.join("runtime"));
            command
                .arg("--runtime-requirement")
                .arg(root.join("requirement.json"));
        }
        (call(&mut command, ""), binary)
    }

    /// Build the program once per backend and compare every input. Returns
    /// the interpreter's JSON run of each input.
    fn compare(&self, program: &Program<'_>, cases: &[(&str, &str)]) -> Vec<Output> {
        let name = program.name;
        let binaries = ["rust", NATIVE[0], NATIVE[1]].map(|backend| {
            let (built, binary) = self.build(program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            (backend, binary)
        });
        let compare = |&(dims, input): &(&str, &str), json: bool| {
            let options = |command: &mut Command| {
                if !dims.is_empty() {
                    command.args(["--dims", dims]);
                }
                if json {
                    command.arg("--json");
                }
            };
            let mut reference = Command::new(TESSERA);
            reference.arg("run").arg(&program.source).arg("-");
            program.select(&mut reference);
            options(&mut reference);
            let expected = call(&mut reference, input);
            for (backend, binary) in &binaries {
                let stock = *backend == "rust";
                // Stock text omits the file (bn-3fa3), and stock builds fail
                // on an Err from an entry other than main (bn-3h4r).
                let returned = text(&expected.stdout).starts_with("⟨result: Err(");
                if stock && (!json || program.only.is_some() && returned) {
                    continue;
                }
                let mut command = Command::new(binary);
                options(&mut command);
                if !stock && Path::new(HEAP_CHECK).exists() {
                    command.env("LD_PRELOAD", HEAP_CHECK);
                    let tunables = "glibc.malloc.check=3:glibc.malloc.perturb=165";
                    command.env("GLIBC_TUNABLES", tunables);
                }
                let actual = call(&mut command, input);
                let context = format!("{name} {backend} dims={dims:?} {input:?} json={json}");
                assert_eq!(
                    (actual.status.code(), text(&actual.stdout)),
                    (expected.status.code(), text(&expected.stdout)),
                    "{context}: {}",
                    text(&actual.stderr)
                );
                if stock && !expected.status.success() {
                    // Stock Rust orders the fields differently.
                    assert_eq!(diagnostic(&actual), diagnostic(&expected), "{context}");
                } else {
                    assert_eq!(text(&actual.stderr), text(&expected.stderr), "{context}");
                }
            }
            expected
        };
        // Text output differs from JSON only in how a failure prints, so one
        // success is enough to compare in both modes.
        let mut printed = false;
        cases
            .iter()
            .map(|case| {
                let expected = compare(case, true);
                if !expected.status.success() || !printed {
                    compare(case, false);
                    printed |= expected.status.success();
                }
                expected
            })
            .collect()
    }

    /// Every native backend must refuse with this operation and message, and
    /// leave no executable, while the interpreter runs the program.
    fn refuses(&self, program: &Program<'_>, input: (&str, &str), expected: (&str, &str)) {
        let name = program.name;
        let mut reference = Command::new(TESSERA);
        reference.arg("run").arg(&program.source).arg("-");
        if !input.0.is_empty() {
            reference.args(["--dims", input.0]);
        }
        let reference = call(&mut reference, input.1);
        assert!(reference.status.success(), "{name}: {reference:?}");
        for backend in NATIVE {
            let (built, binary) = self.build(program, backend);
            assert_eq!(built.status.code(), Some(1), "{name} {backend}: {built:?}");
            assert!(built.stdout.is_empty() && !binary.exists(), "{name}");
            let failure = diagnostic(&built);
            assert_eq!(failure["class"], "unsupported_target", "{name}: {failure}");
            assert_eq!(failure["operation"], expected.0, "{name}: {failure}");
            let message = failure["message"].as_str().unwrap();
            assert!(message.contains(expected.1), "{name}: {message}");
        }
    }

    fn program<'a>(&self, name: &'a str, text: &str) -> Program<'a> {
        let source = self.dir.path().join(format!("{name}.tes"));
        fs::write(&source, text).unwrap();
        Program {
            name,
            source,
            only: None,
        }
    }
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// Programs are independent, and most of their time is one stock build.
fn each<T: Sync>(items: &[T], check: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    check(item);
                }
            });
        }
    });
}

/// The stock suite's programs, generator and seeds. `TESSERA_DIFF_SEED`
/// replays another draw.
#[test]
fn generated_array_cases_match_in_packaged_builds() {
    let packaged = Packaged::new();
    each(&differential::PROGRAMS, |program| {
        let cases: Vec<_> = differential::cases(program).collect();
        let inputs: Vec<_> = cases
            .iter()
            .map(|case| (case.dims.as_str(), case.input.as_str()))
            .collect();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(program.source);
        let built = Program {
            name: Path::new(program.source)
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap(),
            source,
            only: None,
        };
        let outcomes = packaged.compare(&built, &inputs);
        assert_eq!(outcomes.len(), cases.len());
        for (case, outcome) in cases.iter().zip(&outcomes) {
            let context = case.context(program.source, "interpreter");
            match case.failure {
                None => assert!(outcome.status.success(), "{context}: {outcome:?}"),
                Some(failure) => {
                    let actual = diagnostic(outcome);
                    assert_eq!(actual["class"], failure.class.as_str(), "{context}");
                    assert_eq!(actual["operation"], failure.operation, "{context}");
                }
            }
        }
    });
}

type Case = (&'static str, &'static str, &'static [Input]);
type Input = (&'static str, &'static str);
/// A name, a source, an input the interpreter accepts, and the refused
/// operation with part of its message.
type Refusal = (
    &'static str,
    &'static str,
    Input,
    (&'static str, &'static str),
);

/// Programs from `array_observation.rs`.
const ARRAYS: &[Case] = &[
    (
        "captured-views",
        "pack(view) ← () ↦ ⟨flat: view → flatten ∥ copied: view → compact → flatten⟩
f(x) : Matrix Int 3 4 → ⟨strided: Vec Int 4 ∥ compacted: Vec Int 4 ∥ offset: Vec Int 4⟩ ←
  first ← x → sliceAxis 0 0 2 → sliceAxis 1 1 3 → transpose
  offset ← x → sliceAxis 0 1 3 → sliceAxis 1 1 3 → transpose
  a ← pack(first)
  b ← pack(first → compact)
  c ← pack(offset)
  ⟨strided: a().flat ∥ compacted: b().copied ∥ offset: c().flat⟩
",
        &[("", "0 1 2 3 4 5 6 7 8 9 10 11")],
    ),
    (
        "matmul",
        include_str!("../examples/matmul.tes"),
        &[
            ("m=1,k=1,n=1", "3 5"),
            ("m=1,k=1,n=1", "9223372036854775807 2"),
            ("m=2,k=0,n=2", ""),
            ("m=4,k=1,n=16", "2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2 2"),
        ],
    ),
    (
        "attention",
        include_str!("../examples/attention.tes"),
        &[
            ("b=1,h=1,q=1,k=1,d=1,v=1", "1 2 3"),
            ("b=1,h=1,q=1,k=1,d=0,v=1", "3"),
            ("b=1,h=1,q=0,k=1,d=1,v=1", "2 3"),
            ("b=1,h=1,q=1,k=1,d=1,v=0", "2 3"),
            (
                "b=1,h=1,q=1,k=1,d=1,v=1",
                "1.7976931348623157e308 1.7976931348623157e308 1.7976931348623157e308",
            ),
            ("b=1,h=1,q=1,k=1,d=1,v=1", "3"),
            ("invalid", "1 2 3"),
        ],
    ),
    (
        "guard",
        "f(x) : Matrix F32 m 2 → Matrix F32 m 2 ← fixed(x)
fixed(x) : Matrix F32 3 2 → Matrix F32 3 2 ← x
",
        &[("", "1 2"), ("", "1 2 3 4 5 6")],
    ),
    (
        "shared-view",
        include_str!("fixtures/array-helpers/shared-view.tes"),
        &[("", "1 2 3 4 5 6")],
    ),
    (
        "slice-compact",
        "f(x) : Matrix Int m 3 → ⟨rows: Vec Int 3 ∥ columns: Vec Int 2 ∥ empty: Int⟩ ←
  rows ← x → sliceAxis 0 1 3
  totals ← rows → sumAxis 0
  columns ← rows → sliceAxis 1 1 3 → compact → sumAxis 0
  empty ← rows → sliceAxis 0 2 2 → sum
  ⟨rows: totals ∥ columns: columns ∥ empty: empty⟩
",
        &[("", "1 2 3 4 5 6 7 8 9"), ("", "1 2 3 4 5 6")],
    ),
    (
        "specialized-calls",
        "main(a,b,x) : Matrix Int 1 1 × Matrix Int 1 1 × Matrix Int 1 1 → ⟨a: Matrix Int 1 1 ∥ b: Matrix Int 1 1 ∥ again: Matrix Int 1 1⟩ ←
  ⟨a: project(a,x) ∥ b: project(b,x) ∥ again: project(a,x)⟩
project(w,x) : Matrix Int 1 1 × Matrix Int 1 1 → Matrix Int 1 1 ← x @ w
",
        &[("", "2 3 5"), ("", "2 9223372036854775807 5")],
    ),
    (
        "reshaped-window",
        "f(x,witness) : Matrix Int b*c 3 × Vec Int b → ⟨view: Matrix Int b _ ∥ packed: Matrix Int b _⟩ ←
  window ← x → sliceAxis 1 1 3
  view ← window → reshape [b,_]
  packed ← window → compact → reshape [b,_]
  ⟨view: view ∥ packed: packed⟩
",
        &[
            ("b=2", "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20"),
            ("b=0,c=3", ""),
        ],
    ),
    (
        "empty-broadcast",
        "f(x,y) : Matrix Real a 3 × Matrix Real b 3 → Matrix Real _ 3 ← x+y\n",
        &[("a=0,b=1", "1 2 3"), ("a=1,b=1", "1 2 3 4 5 6")],
    ),
];

/// Programs from `collections.rs` and `record_rows.rs`.
const COLLECTIONS: &[Case] = &[
    (
        "literal-length",
        "f() : () → Int ← length([\"a\", \"long\"])\n",
        &[("", "")],
    ),
    (
        "literal-f32",
        "f() : () → Vec F32 2 ← [1, 2.5]\n",
        &[("", "")],
    ),
    (
        "literal-nested",
        "f() : () → Seq (Seq Int) ← [[], [1]]\n",
        &[("", "")],
    ),
    (
        "literal-empty-branch",
        "f(b) : Bool → Seq Int ← if b then [] else [1]\n",
        &[("", "true"), ("", "false")],
    ),
    (
        "nested-slice",
        "f(xs) : Seq (Seq Int) → Seq Int ← slice(0, 1, xs)[0]\n",
        &[("", "[[[2],[]]]"), ("", "[[[\"private\"]]]"), ("", "[[]]")],
    ),
    (
        "text-filter",
        "f(xs) : Seq String → Seq String ← xs → filter([false, true])\n",
        &[("", "[[\"a\",\"b\"]]"), ("", "[[\"a\"]]")],
    ),
    (
        "record-update",
        include_str!("../examples/record-update.tes"),
        &[("", "10"), ("", "9223372036854775807")],
    ),
    (
        "record-row-helper",
        "bump(row) ← ⟨row ∥ count: row.count + 1⟩
main(xs) : Vec Int 2 → Vec Int 2 ←
  row ← bump(⟨count: 0 ∥ items: xs⟩)
  row.items
",
        &[("", "[[3,5]]"), ("", "[[3]]")],
    ),
    (
        "record-order",
        "main(x) : Int → (Int, Int, Int) ←
  base ← ⟨price: x ∥ count: x + 1⟩
  updated ← ⟨base ∥ count: base.count + 1 ∥ price: base.price + 2⟩
  (base.price, updated.price, updated.count)
",
        &[
            ("", "10"),
            ("", "9223372036854775807"),
            ("", "9223372036854775805"),
        ],
    ),
    (
        "record-strict",
        "main(x) : Int → (Int, Int, Int) ←
  base ← ⟨price: x ∥ count: x + 1⟩
  updated ← ⟨base ∥ count: quotient(1, 0) ∥ price: base.price + 2⟩
  (base.price, updated.price, updated.count)
",
        &[("", "9223372036854775807"), ("", "9223372036854775806")],
    ),
];

/// Joined text sequences, collections inside collections, and pipelines over
/// rows, all in `fixtures/native-coverage/nested-collections.tes`.
const NESTED: &str = "tests/fixtures/native-coverage/nested-collections.tes";
const ENTRIES: &[(&str, &[Input])] = &[
    (
        "appended",
        &[
            ("", "[[],[]]"),
            ("", "[[\"a\",\"é\"],[\"\",\"b\"]]"),
            ("", "[[\"a\"],[]]"),
            ("", "[[\"a\"],[1]]"),
        ],
    ),
    (
        "joined",
        &[
            ("", "[[]]"),
            ("", "[[[\"a\",\"é\"],[],[\"\",\"b\"]]]"),
            ("", "[[[\"a\"],[1]]]"),
        ],
    ),
    (
        "split",
        &[("", "[[]]"), ("", "[[\"a b\",\"\",\"é  c d\"]]")],
    ),
    (
        "labelled",
        &[
            ("", "[[],[]]"),
            ("", "[[\"a\",\"b\"],[1,0]]"),
            // The second item fails before the third is read.
            ("", "[[\"a\",\"b\"],[1,2,-1]]"),
            ("", "[[\"a\",\"b\"],[1,-1,2]]"),
        ],
    ),
    (
        "mixed",
        &[("", "[[],[]]"), ("", "[[\"a\",\"é\"],[\"\",\"b\",\"c\"]]")],
    ),
    (
        "windowed",
        &[
            ("", "[[\"a\",\"b\",\"c\"],2]"),
            ("", "[[\"a\"],0]"),
            ("", "[[],1]"),
        ],
    ),
    (
        "scaled",
        &[
            ("", "[[],0]"),
            ("", "[[[4,2],[],[3]],2]"),
            ("", "[[[],[1]],0]"),
            ("", "[[[1],[-9223372036854775808]],-1]"),
        ],
    ),
    (
        "totals",
        &[
            ("", "[[]]"),
            (
                "",
                "[[{\"name\":\"é\",\"cells\":[1,2]},{\"name\":\"\",\"cells\":[]}]]",
            ),
            (
                "",
                "[[{\"name\":\"a\",\"cells\":[]},{\"name\":\"é\",\"cells\":[9223372036854775807,1]}]]",
            ),
            ("", "[[{\"name\":\"é\"}]]"),
        ],
    ),
    (
        "grouped",
        &[("", "[[]]"), ("", "[[\"b\",\"é\",\"ab\",\"\",\"c\"]]")],
    ),
];

/// Ranked maps are bn-3pvq, dense values inside a program bn-lsy2, and
/// `fromRunes` bn-2mgn.
const REFUSED: &[Refusal] = &[
    (
        "captured-row-maps",
        include_str!("fixtures/native-coverage/map-rows.tes"),
        ("", "1 2 3 4 10 20"),
        ("mapRows", RANKED),
    ),
    (
        "nested-row-map",
        "inc(x) ← x + 1
row(x) ← map(inc,x)
f(x) : Matrix Int m 2 → Matrix Int m 2 ← mapRows(row,x)
",
        ("m=2", "1 2 3 4"),
        ("mapRows", RANKED),
    ),
    (
        "collection-values",
        include_str!("fixtures/collection-values.tes"),
        ("", ""),
        ("entry", DENSE),
    ),
    (
        "matrix-index",
        "f() : () → Int ← [[1, 2], [3, 4]][1][0]\n",
        ("", ""),
        ("literal", DENSE),
    ),
    (
        "stack-inferred",
        "f(xs) : Seq (Seq Int) → Matrix Int _ _ ← xs → stack\n",
        ("", "[[[1,2],[3,4]]]"),
        ("entry", DENSE),
    ),
    (
        "stack-declared",
        "f(xs) : Seq (Seq Int) → Matrix Int _ 3 ← stack(xs)\n",
        ("", "[[]]"),
        ("entry", DENSE),
    ),
    (
        "stack-rows",
        "f(xs) : Seq (Vec Int 3) → Matrix Int _ _ ← stack(xs)\n",
        ("", "[[]]"),
        ("entry", DENSE),
    ),
    (
        "stack-empty",
        "f() : () → Matrix Int 0 3 ← stack([])\n",
        ("", ""),
        ("entry", DENSE),
    ),
    (
        "stack-equal",
        "f(a, b) : Seq (Vec Int 3) × Seq (Vec Int 4) → Bool ← stack(a) = stack(b)\n",
        ("", "[[],[]]"),
        ("stack", DENSE),
    ),
    (
        "vector-filters",
        "f(xs, nums) : Seq String × Vec Int 3 → ⟨a: Seq String ∥ b: Vec Int _ ∥ c: Vec Int _⟩ ←
  ⟨a: xs → filter([false, true]) ∥ b: filter([true, false, true], nums) ∥ c: filter([false, false, false], nums)⟩
",
        ("", r#"[["a","b"], [1,2,3]]"#),
        ("filter", OUTSIDE),
    ),
    (
        "vector-filter-extent",
        "f(xs) : Vec Int 3 → Vec Int 2 ← xs → filter([true, true, false])\n",
        ("", "[[1,2,3]]"),
        ("filter", OUTSIDE),
    ),
    (
        "dense-record",
        "type Row ← ⟨matrix: Matrix F32 _ _ ∥ price: Int ∥ mask: Vec Bool _ ∥ counts: Vec Int _ ∥ label: String⟩
main(r) : Row → Row ← bump(r)
bump(r) ← ⟨r ∥ price: r.price + 1⟩
",
        (
            "",
            r#"[{"matrix":[[1,2]],"price":7,"mask":[true,false],"counts":[4,8],"label":"old"}]"#,
        ),
        ("entry", DENSE),
    ),
    (
        "record-extent",
        "main(row, cells) : ⟨cells: Vec Int 2 ∥ label: String⟩ × Vec Int _ → ⟨cells: Vec Int 2 ∥ label: String⟩ ←
  ⟨row ∥ cells: cells⟩
",
        ("", r#"[{"cells":[0,0],"label":"same"},[1,2]]"#),
        (
            "record update",
            "a fixed extent inside a nested value needs a run-time check",
        ),
    ),
    (
        "from-runes",
        "main(xs) : Seq Rune → String ← fromRunes(xs)\n",
        ("", r#"[["é","a"]]"#),
        ("fromRunes", OUTSIDE),
    ),
];
const RANKED: &str = "outside the native array subset";
const DENSE: &str = "native collections require admitted flat Int, Rune or String layouts";
const OUTSIDE: &str = "operation is outside the native scalar subset";

fn verify(programs: &[Case]) {
    let packaged = Packaged::new();
    each(programs, |(name, source, cases)| {
        let outcomes = packaged.compare(&packaged.program(name, source), cases);
        let succeeds = outcomes.iter().any(|run| run.status.success());
        // Every input of this program divides by zero or overflows first.
        assert_eq!(succeeds, *name != "record-strict", "{name}");
    });
}

#[test]
fn array_suite_programs_match_in_packaged_builds() {
    verify(ARRAYS);
}

#[test]
fn collection_suite_programs_match_in_packaged_builds() {
    verify(COLLECTIONS);
}

#[test]
fn nested_collections_and_row_pipelines_match_in_packaged_builds() {
    let packaged = Packaged::new();
    each(ENTRIES, |(name, cases)| {
        let program = Program {
            name,
            source: Path::new(env!("CARGO_MANIFEST_DIR")).join(NESTED),
            only: Some(name),
        };
        let outcomes = packaged.compare(&program, cases);
        assert!(outcomes.iter().any(|run| run.status.success()), "{name}");
    });
}

#[test]
fn unsupported_suite_programs_are_refused_without_an_artifact() {
    let packaged = Packaged::new();
    each(REFUSED, |&(name, source, input, expected)| {
        packaged.refuses(&packaged.program(name, source), input, expected);
    });
}
