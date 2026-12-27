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
#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, call, diagnostic, each};
use std::{fmt::Write, fs, path::Path, process::Command};

/// Two examples whose arrays need `sqrt`, one of them under `grad`.
#[test]
fn examples_with_roots_match() {
    let packaged = Packaged::new();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let cells = |count: usize| {
        let cells = (0..count).map(|i| ((i * 7 % 11) as f64 / 3. - 1.5).to_string());
        cells.collect::<Vec<_>>().join(" ")
    };
    let [small, wide] = [cells(6 + 12 + 8 + 4), cells(48 + 96 + 64 + 16)];
    let mlp = [
        ("n=2,d=3,h=4,k=2", small.as_str()),
        ("n=4,d=12,h=8,k=8", &wide),
        ("n=1,d=1,h=1,k=1", "1e200 1 1 1"),
    ];
    let stats = [
        ("n=4", "1 2 4 8.5"),
        ("n=1", "3"),
        ("n=0", ""),
        ("n=2", "1e200 -1e200"),
    ];
    each(
        &[("gpu-mlp", &mlp[..]), ("std-stats", &stats[..])],
        |&(name, cases)| {
            let program = Program {
                source: examples.join(format!("{name}.tes")),
                ..packaged.program(name, "")
            };
            let results = packaged.compare(&program, cases);
            assert!(results[0].status.success(), "{:?}", results[0]);
        },
    );
}

/// The normalized feed-forward step of the decoder examples, whose other
/// operations have no native lowering yet (bn-27gf4).
#[test]
fn f32_layer_norm_matches_in_a_training_step() {
    let packaged = Packaged::new();
    let source = "use std.nn (layerNormRowsF32)
step(x, up, down) : Matrix F32 t d × Matrix F32 d f × Matrix F32 f d → ⟨y: Matrix F32 t d ∥ dx: Matrix F32 t d ∥ dup: Matrix F32 d f ∥ ddown: Matrix F32 f d⟩ ←
  z ← layerNormRowsF32(x) @ up
  activated ← (z × 0.5) × (1.0 + (z / ((1.0 + z²) → sqrt)))
  y ← (x + (activated @ down)) → layerNorm 1
  loss ← sum ((y - x)²)
  ⟨y: y ∥ dx: grad(loss, x) ∥ dup: grad(loss, up) ∥ ddown: grad(loss, down)⟩
";
    let cells = |count: usize, scale: f32| {
        let cells = (0..count).map(|i| (((i * 7 % 23) as f32 / 9. - 1.2) * scale).to_string());
        cells.collect::<Vec<_>>().join(" ")
    };
    let [small, wide, steep] = [cells(6 + 24, 1.), cells(80 + 512, 0.3), cells(6 + 24, 1e19)];
    let cases = [
        ("t=2,d=3,f=4", small.as_str()),
        ("t=5,d=16,f=16", &wide),
        ("t=2,d=3,f=4", &steep),
        ("t=0,d=1,f=1", "1 2"),
        ("t=1,d=0,f=2", ""),
    ];
    let program = Program {
        only: Some("step"),
        ..packaged.program("norms", source)
    };
    let results = packaged.compare(&program, &cases);
    assert!(results[0].status.success(), "{:?}", results[0]);
    assert!(!results[2].status.success(), "{:?}", results[2]);
}

/// One attention head and its loss, as in the decoder examples.
#[test]
fn a_causal_head_and_its_loss_match() {
    let packaged = Packaged::new();
    let source = "step(x, q, k, v, o, labels) : Matrix F32 t d × Matrix F32 d 2 × Matrix F32 d 2 × Matrix F32 d 2 × Matrix F32 2 c × Vec F32 t → ⟨losses: Vec F32 t ∥ dx: Matrix F32 t d ∥ dq: Matrix F32 d 2 ∥ dk: Matrix F32 d 2 ∥ dv: Matrix F32 d 2 ∥ do: Matrix F32 2 c⟩ ←
  a ← x → layerNorm 1
  p ← causalSoftmax(((a @ q) @ ((a @ k) → transpose)) × 0.7)
  losses ← crossEntropy((p @ (a @ v)) @ o, labels)
  loss ← sum losses
  ⟨losses: losses ∥ dx: grad(loss, x) ∥ dq: grad(loss, q) ∥ dk: grad(loss, k) ∥ dv: grad(loss, v) ∥ do: grad(loss, o)⟩
rows(x) : Matrix F32 m n → Matrix F32 m n ← x → softmax 1
batches(x) : Array F32 [b,n,n] → Array F32 [b,n,n] ← causalSoftmax(x)
";
    let cells = |count: usize, scale: f32, labels: &str| {
        let cells = (0..count).map(|i| (((i * 7 % 23) as f32 / 9. - 1.2) * scale).to_string());
        cells.collect::<Vec<_>>().join(" ") + " " + labels
    };
    // t d + 3 (2 d) + 2 c cells before the t labels.
    let good = cells(12 + 18 + 8, 1., "0 3 1 -0");
    let bad = cells(12 + 18 + 8, 1., "0 4 1 0.5");
    let steep = cells(12 + 18 + 8, 1e18, "0 3 1 2");
    let head = [
        ("t=4,d=3,c=4", good.as_str()),
        ("t=4,d=3,c=4", &bad),
        ("t=4,d=3,c=4", &steep),
        ("t=0,d=1,c=1", "1 2 3 4 5 6 7 8"),
    ];
    let rows = [
        ("m=2,n=3", "1 2 3 -3e38 3e38 0"),
        ("m=2,n=0", ""),
        ("m=0,n=2", ""),
    ];
    let batches = [("b=2,n=2", "1 2 3 4 -3e38 3e38 3e38 -200"), ("b=2,n=0", "")];
    each(
        &[
            ("step", &head[..]),
            ("rows", &rows[..]),
            ("batches", &batches[..]),
        ],
        |&(entry, cases)| {
            let program = Program {
                only: Some(entry),
                ..packaged.program(entry, source)
            };
            let results = packaged.compare(&program, cases);
            assert!(results[0].status.success(), "{:?}", results[0]);
        },
    );
}

/// Tokens, positions and a batch that is only a factor of an input axis, as in
/// `batched-symbolic.tes`.
#[test]
fn a_symbolic_batch_and_its_embeddings_match() {
    let packaged = Packaged::new();
    let source = "step(tokens, positions, emb, pos, labels) : Vec F32 b*c × Vec F32 b*c × Matrix F32 v d × Matrix F32 c d × Vec F32 b*c → ⟨loss: F32 ∥ demb: Matrix F32 v d ∥ dpos: Matrix F32 c d⟩ ←
  x ← embedding(emb, tokens) + embedding(pos, positions)
  q ← x → reshape [b,c,d]
  y ← (causalSoftmax(q @ (q → transpose)) @ q) → reshape [b*c,d]
  loss ← sum (crossEntropy(y @ (emb → transpose), labels))
  ⟨loss: loss ∥ demb: grad(loss, emb) ∥ dpos: grad(loss, pos)⟩
tied(e, t, w) : Matrix F32 v d × Vec F32 n × Matrix F32 n d → Matrix F32 v d ← grad(sum ((embedding(e, t) × w) @ (e → transpose)), e)
sums(x) : Vec Int a*b → Vec Int a ← x → reshape [a,b] → sumAxis 1
rows(x, y) : Matrix Int m n × Vec Int a*b → Vec Int m ← x → mapRows(r ↦ sum ((y → reshape [a,b] → sumAxis 0) × (y → reshape [a,b] → sumAxis 0)) + sum r)
";
    let weights = |count: usize| {
        let cells = (0..count).map(|i| ((i * 7 % 23) as f32 / 9. - 1.2).to_string());
        cells.collect::<Vec<_>>().join(" ")
    };
    // b=2, c=3, v=4, d=2: repeated tokens, and positions by row.
    let model = weights(8 + 6);
    let good = format!("1 3 1 1 0 -0 0 1 2 0 1 2 {model} 3 1 1 0 2 3");
    let token = format!("1 3 1 1 4 9 0 1 2 0 1 2 {model} 3 1 1 0 2 3");
    let position = format!("1 3 1 1 0 0 0 1 2 0 3 2 {model} 3 1 1 0 2 3");
    let none = weights(4);
    let step = [
        ("b=2,c=3,v=4,d=2", good.as_str()),
        ("c=3,v=4,d=2", &good),
        ("b=2,c=3,v=4,d=2", &token),
        ("b=2,c=3,v=4,d=2", &position),
        ("b=2,c=0,v=2,d=2", &none),
        ("b=2,c=4,v=4,d=2", &good),
    ];
    let tied = [
        ("v=2,d=1,n=4", "1 1 0 0 1 0 1e8 1 -1e8 0.3"),
        ("v=2,d=1,n=4", "1 1 0 0 1 0 3e38 3e38 0 0"),
        ("v=2,d=0,n=2", "0 2"),
    ];
    let sums = [
        ("a=2,b=3", "1 2 3 4 5 6"),
        ("a=3", "1 2 3 4 5 6"),
        ("a=3,b=0", ""),
        ("a=4", "1 2 3 4 5 6"),
        ("a=4000000000,b=0", ""),
    ];
    let rows = [
        ("m=3,n=1,a=2,b=2", "1 2 3 1 2 3 4"),
        ("m=0,n=1,a=2,b=2", "1 2 3 4"),
    ];
    each(
        &[
            ("step", &step[..]),
            ("tied", &tied[..]),
            ("sums", &sums[..]),
            ("rows", &rows[..]),
        ],
        |&(entry, cases)| {
            let program = Program {
                only: Some(entry),
                ..packaged.program(entry, source)
            };
            let results = packaged.compare(&program, cases);
            assert!(results[0].status.success(), "{:?}", results[0]);
        },
    );
}

/// Every gradient of a decoder on one sequence, and of the stacked one with a
/// symbolic batch.
#[test]
fn decoder_examples_match_with_their_gradients() {
    let packaged = Packaged::new();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let weights = |count: usize| {
        let cells = (0..count).map(|i| (((i * 37 + 7) % 53) as f32 / 200. - 0.13).to_string());
        cells.collect::<Vec<_>>().join(" ")
    };
    // The embeddings, the heads, one or two feed-forward pairs, the output.
    let decoder = weights(5 * 3 + 6 * 3 + 8 * 3 * 16 + 2 * 3 * 7 + 3 * 5);
    let symbolic = weights(5 * 3 + 3 * 3 + 32 * 3 * 32 + 4 * 3 * 7 + 3 * 5);
    let sequence = |last| format!("1 4 1 1 0 2 4 1 1 0 2 {last} {decoder}");
    let batch = |last| format!("1 4 1 1 0 2 4 1 1 0 2 {last} 0 1 2 0 1 2 {symbolic}");
    each(
        &[
            ("decoder", "t=6,v=5,d=3,f=7", [sequence(3), sequence(5)]),
            (
                "batched-symbolic",
                "batch=2,context=3,v=5,d=3,f=7",
                [batch(3), batch(5)],
            ),
        ],
        |(name, dims, inputs)| {
            let program = Program {
                source: examples.join(format!("{name}.tes")),
                ..packaged.program(name, "")
            };
            let cases = [(*dims, inputs[0].as_str()), (*dims, inputs[1].as_str())];
            let results = packaged.compare(&program, &cases);
            assert!(results[0].status.success(), "{:?}", results[0]);
            assert!(!results[1].status.success(), "{:?}", results[1]);
        },
    );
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
            stock: true,
            fusion: false,
            effects: false,
            flags: &[],
            grants: &[],
            at_limit: false,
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

/// A row that is renamed or removed must also go from the parts and gaps that
/// name it. CI replays one of the parts.
#[test]
fn the_inventory_of_the_gate_is_valid() {
    let output = std::process::Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "tests/native_cpu_coverage.py", "--validate"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// Of the programs with effects under `unsupported-cpu-profiles` in
/// native_cpu_coverage.json, only the one with `printError` builds.
#[test]
fn native_builds_print_error_and_refuse_the_other_profiles() {
    const SOURCE: &str = "tests/fixtures/native-coverage/print-error.tes";
    let packaged = Packaged::new();
    let program = |source: &str, only| Program {
        name: "profile",
        source: Path::new(env!("CARGO_MANIFEST_DIR")).join(source),
        only,
        stock: false,
        fusion: false,
        effects: true,
        flags: &[],
        grants: &[],
        at_limit: false,
    };
    // Standard error holds what the program prints, and then a diagnostic.
    let runs = |executable: &Path, arguments: &[&str]| {
        let mut outcomes = Vec::new();
        for flags in [&["--stderr"][..], &["--stderr", "--json"], &["--json"], &[]] {
            for input in ["[\"é\\nb\"]", "[\"\"]", "[\"a\\u0000b\"]", "[1]", "[", ""] {
                let mut command = Command::new(executable);
                command.args(arguments).args(flags);
                let result = call(&mut command, input);
                outcomes.push((flags.to_vec(), input, result));
            }
        }
        outcomes
    };
    // Only standard output can show that a failed write is an Err and no abort.
    let full = |executable: &Path, arguments: &[&str]| {
        let full = fs::File::options().write(true).open("/dev/full").unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "echo '[\"a\"]' | \"$0\" \"$@\""]);
        command.arg(executable).args(arguments).arg("--stderr");
        command.stderr(full).output().unwrap()
    };
    let scratch = tempfile::tempdir().unwrap();
    let handled = Program {
        name: "handled",
        source: scratch.path().join("handled.tes"),
        ..program(SOURCE, None)
    };
    fs::write(
        &handled.source,
        "use std.io (printError)
main(text) : String → Int ←
  match printError(text)
    Ok(_) → 1
    Err(_) → 2
",
    )
    .unwrap();
    let source = program(SOURCE, None).source;
    let expected = runs(
        Path::new(env!("CARGO_BIN_EXE_tessera")),
        &["run", source.to_str().unwrap(), "-"],
    );
    let (_, _, first) = &expected[0];
    assert!(first.status.success(), "{first:?}");
    assert_eq!(first.stdout, "⟨result: Ok(())⟩\n".as_bytes());
    assert_eq!(first.stderr, "é\nb\n".as_bytes());
    let unwritten = full(
        Path::new(env!("CARGO_BIN_EXE_tessera")),
        &["run", handled.source.to_str().unwrap(), "-"],
    );
    assert_eq!(unwritten.stdout, "⟨result: 2⟩\n".as_bytes());
    assert!(expected.iter().any(|(flags, _, result)| {
        flags == &["--json"] && diagnostic(result)["class"] == "missing_provider"
    }));
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program(SOURCE, None), backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        assert_eq!(runs(&binary, &[]), expected, "{backend}");
        fs::remove_file(&binary).unwrap();
        let (built, binary) = packaged.build(&handled, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        assert_eq!(full(&binary, &[]), unwritten, "{backend}");

        for (source, only, class, operation, message) in [
            (
                "examples/loop-progress.tes",
                Some("retries"),
                "unsupported_target",
                "entry",
                "--native-effects requires an ordered host entry",
            ),
            (
                "tests/fixtures/scoped_origins/aligned.tes",
                None,
                "unsupported_target",
                "withParameters",
                "native builds do not support the operation 'withParameters'",
            ),
            (
                "tests/fixtures/scoped_origins/restore_id.tes",
                None,
                "missing_provider",
                "tenant.restore",
                "no provider bound for tenant.restore",
            ),
        ] {
            let (built, binary) = packaged.build(&program(source, only), backend);
            assert_eq!(built.status.code(), Some(1), "{backend} {source}");
            assert!(built.stdout.is_empty() && !binary.exists());
            let failure = diagnostic(&built);
            assert_eq!(failure["class"], class, "{backend}: {failure}");
            assert_eq!(failure["operation"], operation, "{backend}: {failure}");
            let actual = failure["message"].as_str().unwrap();
            assert!(actual.contains(message), "{backend}: {failure}");
        }
    }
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
        "stack-inferred",
        "f(xs) : Seq (Seq Int) → Matrix Int _ _ ← xs → stack\n",
        &[("", "[[[1,2],[3,4]]]"), ("", "[[[1,2],[3]]]"), ("", "[[]]")],
    ),
    (
        "stack-declared",
        "f(xs) : Seq (Seq Int) → Matrix Int _ 3 ← stack(xs)\n",
        &[("", "[[]]"), ("", "[[[1,2,3]]]"), ("", "[[[1,2]]]")],
    ),
    (
        "stack-rows",
        "f(xs) : Seq (Vec Int 3) → Matrix Int _ _ ← stack(xs)\n",
        &[("", "[[]]"), ("", "[[[1,2,3]]]")],
    ),
    (
        "stack-empty",
        "f() : () → Matrix Int 0 3 ← stack([])\n",
        &[("", "")],
    ),
    (
        "stack-equal",
        "f(a, b) : Seq (Vec Int 3) × Seq (Vec Int 4) → Bool ← stack(a) = stack(b)\n",
        &[("", "[[],[]]"), ("", "[[[1,2,3]],[[1,2,3,4]]]")],
    ),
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
        "captured-row-maps",
        include_str!("fixtures/native-coverage/map-rows.tes"),
        &[
            ("", "1 2 3 4 10 20"),
            ("", "10 20"),
            ("", "1 2 3 9223372036854775807 10 20"),
        ],
    ),
    (
        "nested-row-map",
        "inc(x) ← x + 1
row(x) ← map(inc,x)
f(x) : Matrix Int m 2 → Matrix Int m 2 ← mapRows(row,x)
",
        &[("m=2", "1 2 3 4"), ("m=0", ""), ("", "1 2 3 9223372036854775807")],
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
        "f(x,y) : Matrix F64 a 3 × Matrix F64 b 3 → Matrix F64 _ 3 ← x+y\n",
        &[("a=0,b=1", "1 2 3"), ("a=1,b=1", "1 2 3 4 5 6")],
    ),
];

/// Programs from `collections.rs` and `record_rows.rs`.
const COLLECTIONS: &[Case] = &[
    // The mask counts pairs, not the words that hold them.
    (
        "pair-filter",
        "f(xs) : Seq (Int, Int) → Seq (Int, Int) ← xs → filter([true, false])\n",
        &[
            ("", "[[[1,2],[3,4]]]"),
            ("", "[[[1,2]]]"),
            ("", "[[[1,2],[3,4],[5,6],[7,8]]]"),
        ],
    ),
    (
        "retained-runes",
        include_str!("fixtures/retained-runes.tes"),
        &[
            ("", r#"["aλ文",[2,1,1]]"#),
            ("", r#"["",[]]"#),
            ("", r#"["aλ",[0,2]]"#),
        ],
    ),
    (
        "record-extent",
        "main(row, cells) : ⟨cells: Vec Int 2 ∥ label: String⟩ × Vec Int _ → ⟨cells: Vec Int 2 ∥ label: String⟩ ←
  ⟨row ∥ cells: cells⟩
",
        &[
            ("", r#"[{"cells":[0,0],"label":"same"},[1,2]]"#),
            ("", r#"[{"cells":[0,0],"label":"same"},[1]]"#),
        ],
    ),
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
        "vector-filters",
        "f(xs, nums) : Seq String × Vec Int 3 → ⟨a: Seq String ∥ b: Vec Int _ ∥ c: Vec Int _⟩ ←
  ⟨a: xs → filter([false, true]) ∥ b: filter([true, false, true], nums) ∥ c: filter([false, false, false], nums)⟩
",
        &[("", r#"[["a","b"], [1,2,3]]"#)],
    ),
    (
        "vector-filter-extent",
        "f(xs) : Vec Int 3 → Vec Int 2 ← xs → filter([true, true, false])\n",
        &[("", "[[1,2,3]]")],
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
    (
        "collection-values",
        include_str!("fixtures/collection-values.tes"),
        &[("", "")],
    ),
    (
        "matrix-index",
        "main(s) : String → Int ← [[1, 2], [3, 4]][1][0]\n",
        &[("", "[\"s\"]")],
    ),
    (
        "dense-record",
        "type Row ← ⟨matrix: Matrix F32 _ _ ∥ price: Int ∥ mask: Vec Bool _ ∥ counts: Vec Int _ ∥ label: String⟩
main(r) : Row → Row ← bump(r)
bump(r) ← ⟨r ∥ price: r.price + 1⟩
",
        &[(
            "",
            r#"[{"matrix":[[1,2]],"price":7,"mask":[true,false],"counts":[4,8],"label":"old"}]"#,
        )],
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

/// The operations on bits are bn-2xq48.
const REFUSED: &[Refusal] = &[(
    "bit-and",
    "use std.bits (bitAnd)\nf(n) : Int → Int ← bitAnd(n, 5)\n",
    ("", "6"),
    ("intAnd", OUTSIDE),
)];
const OUTSIDE: &str = "native builds do not support the operation '";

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
            stock: true,
            fusion: false,
            effects: false,
            flags: &[],
            grants: &[],
            at_limit: false,
        };
        let outcomes = packaged.compare(&program, cases);
        assert!(outcomes.iter().any(|run| run.status.success()), "{name}");
    });
}

/// A row keeps every lane, also those of the case that is not selected, and
/// equality of rows reads all of them (bn-2zj8r).
#[test]
fn bools_of_unselected_cases_do_not_reach_rows() {
    let packaged = Packaged::new();
    let source = "\
pick(k, v) : Int × Bool → Option Bool ← if k > 5 then Some(v) else None

one(r) : Option Bool → Seq (Option Bool) ← [r]

same(a, b) : Seq (Option Bool) × Seq (Option Bool) → Bool ← a = b

main(k) : Int → (Bool, Seq (Option Bool)) ←
  picked ← one(pick(k, k > 1))
  (same(picked, one(None)), picked)
";
    let program = packaged.program("unselected-bool", source);
    let outcomes = packaged.compare(&program, &[("", "1"), ("", "2"), ("", "7")]);
    let expected = [
        "⟨result: (true, [None])⟩\n",
        "⟨result: (true, [None])⟩\n",
        "⟨result: (false, [Some(true)])⟩\n",
    ];
    for (outcome, expected) in outcomes.iter().zip(expected) {
        assert_eq!(std::str::from_utf8(&outcome.stdout).unwrap(), expected);
    }
}

/// Payload types and a value of each, for the `k` of the entry.
const PAYLOADS: &[(&str, &str)] = &[
    ("Bool", "k > 1"),
    ("Int", "k + 1"),
    ("F64", "if k > 1 then 1.5 else 2.5"),
    ("Rune", "if k > 1 then 'a' else 'b'"),
    ("String", "f\"v{k}\""),
    ("(Bool, Int)", "(k > 1, k)"),
    ("(Bool, Bool)", "(k > 1, k > 0)"),
    ("(String, Bool)", "(f\"v{k}\", k > 1)"),
    ("Option Bool", "Some(k > 1)"),
    ("Result Bool Bool", "Err(k > 1)"),
    ("Seq Bool", "[k > 1, k > 0]"),
    ("Seq Int", "[k, k]"),
];

/// A type around the payload `T`, a value that selects the payload `v` only for
/// a large `k`, and the value that never does.
const WRAPPERS: &[(&str, &str, &str)] = &[
    ("Option T", "if k > 5 then Some(v) else None", "None"),
    ("Result Int T", "if k > 5 then Err(v) else Ok(k)", "Ok(k)"),
    ("Result T Int", "if k > 5 then Ok(v) else Err(k)", "Err(k)"),
    (
        "(Int, Option T)",
        "(k, if k > 5 then Some(v) else None)",
        "(k, None)",
    ),
];

/// A row keeps every lane of its value, also those of the case that is not
/// selected, and equality of rows reads all of them (bn-2zj8r). One program
/// has every payload in every wrapper; each result is named after its helper.
#[test]
fn lanes_of_unselected_cases_do_not_reach_rows() {
    let mut helpers = String::new();
    let (mut equal, mut kept) = (Vec::new(), Vec::new());
    for (i, (payload, value)) in PAYLOADS.iter().enumerate() {
        let inner = if payload.contains(' ') && !payload.starts_with('(') {
            format!("({payload})")
        } else {
            payload.to_string()
        };
        writeln!(helpers, "value{i}(k) : Int → {payload} ← {value}\n").unwrap();
        for (j, (wrapper, picked, other)) in WRAPPERS.iter().enumerate() {
            let (id, ty) = (format!("{i}x{j}"), wrapper.replace('T', &inner));
            let item = if ty.starts_with('(') {
                ty.clone()
            } else {
                format!("({ty})")
            };
            writeln!(
                helpers,
                "pick{id}(k, v) : Int × {payload} → {ty} ← {picked}\n\n\
                 one{id}(r) : {ty} → Seq {item} ← [r]\n\n\
                 same{id}(a, b) : Seq {item} × Seq {item} → Bool ← a = b\n\n\
                 equal{id}(k) : Int → Bool ← same{id}(one{id}(pick{id}(k, value{i}(k))), one{id}({other}))\n\n\
                 kept{id}(k) : Int → Seq {item} ← map(i ↦ pick{id}(i, value{i}(i)), [k, k + 4, k + 5])\n"
            )
            .unwrap();
            equal.push(id.clone());
            kept.push((id, item));
        }
    }
    let differing = equal
        .iter()
        .map(|id| format!("if equal{id}(k) then \"\" else \"{id} \""))
        .map(|text| format!("({text})"))
        .collect::<Vec<_>>()
        .join(", ");
    let (types, values): (Vec<_>, Vec<_>) = kept
        .iter()
        .map(|(id, item)| (format!("Seq {item}"), format!("kept{id}(k)")))
        .unzip();
    let source = format!(
        "{helpers}pub equality(k) : Int → Seq String ← [{differing}]\n\n\
         pub storage(k) : Int → ({}) ← ({})\n",
        types.join(", "),
        values.join(", "),
    );
    let packaged = Packaged::new();
    each(&["equality", "storage"], |entry| {
        let program = Program {
            only: Some(entry),
            stock: false,
            ..packaged.program(entry, &source)
        };
        let outcomes = packaged.compare(&program, &[("", "1"), ("", "2"), ("", "7")]);
        assert!(outcomes.iter().all(|run| run.status.success()), "{entry}");
    });
}

#[test]
fn unsupported_suite_programs_are_refused_without_an_artifact() {
    let packaged = Packaged::new();
    each(REFUSED, |&(name, source, input, expected)| {
        packaged.refuses(&packaged.program(name, source), input, expected);
    });
}
