// structured conflict at tests/native_cli/contracts.rs
// base blob: d667a9fa6cbd4289642fb41c39282fdc6a81afb5
// side epoch blob: 15ff0c82e375c5caab4575e164ba10b7bf970ca1
// side large-ints blob: 802c7fe3b0ca76b0b3764a2f0d610f3b277f668c

//! Top-level vector contracts in packaged and stock CPU builds.
//!
//! Every executable must reproduce `tessera run`: preconditions after input
//! admission and before the body, body failures, then promises in
//! declaration order, each with the interpreter's class, operation,
//! message, counts and source span.
use super::{TESSERA, call, fs, limit::stopped_at_limit, success};
use std::{path::Path, process::Command};

const PROMISES: &str = "pub main(input)\n  spec\n    ensures result nondecreasing\n    ensures length result = 2\n  ← input → take 3\n";
const ORDER: &str = "pub main(input)\n  spec\n    requires input nonempty\n    requires input distinct-count ≥ 2\n    ensures result positive\n  ← sum input\n";
const FORMULA: &str =
    "pub main(input)\n  spec\n    ensures result product-of input\n  ← length input\n";
// The leading-header spelling reaches the same clauses.
const RELATION: &str = "ensures result permutation-of input\nensures result smallest-of input\nf(xs) ← xs → sort → take 2\n";
const SORTED: &str = "pub main(input)\n  spec\n    ensures nondecreasing result\n    ensures permutationOf(result, input)\n  ← sort input\n";
// Promises on both fields, not in field order.
const RECORD: &str = "pub main(input)\n  spec\n    requires input nonempty\n    ensures length result.top = 2\n    ensures result.total positive\n    ensures result.total sum-of input\n    ensures result.top smallest-of input\n  ←\n    ⟨total: sum input ∥ top: input → sort → take 2⟩\n";
const TYPED_RECORD: &str = "pub main(input) : Vec Int n → ⟨x: Vec Int n ∥ s: Int⟩\n  spec\n    ensures result.s positive\n    ensures result.x distinct\n  ← ⟨x: input + input ∥ s: sum input⟩\n";
// `result.x` ends one fused region and feeds the next.
const FUSED_RECORD: &str = "pub main(input)\n  spec\n    ensures result.x submultiset-of input\n    ensures result.s positive\n  ←\n    b ← (input + input) - input\n    ⟨x: b ∥ s: sum (b + b)⟩\n";
// The input itself is published beside a derived field.
const INPUT_FIELD: &str = "pub main(input)\n  spec\n    ensures permutationOf(result.xs, input)\n    ensures result.n count-of input\n    ensures result.xs positive\n  ← ⟨xs: input ∥ n: length input⟩\n";
const FUSED_SORT: &str = "pub main(input)\n  spec\n    ensures nondecreasing result\n    ensures smallestOf(result, input)\n  ← ((input + input) - input) → sort → take 2\n";
// The first stage's array is freed before the last stage. The promises still
// compare against the original input.
const CHAINED: &str = "pub main(input)\n  spec\n    requires positive input\n    ensures permutationOf(result, input)\n  ← ((input + input) + input) - (input + input)\n";
const CHAINED_FAILS: &str = "pub main(input)\n  spec\n    requires input nonempty\n    ensures permutationOf(result, input)\n  ← ((input + input) + input) + input\n";

/// Text each build's dump must contain, without and with `--native-fusion`.
type Dumps = [&'static [&'static str]; 2];

pub(super) fn verify(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &impl Fn(&str, &Path, &Path, &Path) -> Command,
) {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/contract.tes");
    let large = (0..2000)
        .map(|i| ((i * 7919) % 2003 - 1000).to_string())
        .collect::<Vec<_>>()
        .join(" ");
    const HALF: &str = "4611686018427387904";
    let cases: &[(&str, Option<&str>, &[&str], Dumps)] = &[
        (
            // Precondition failures precede the body's `take 3` failure.
            "contract-example",
            None,
            &["1", "", "5 3 9 -1", "5 3 9 1", "4 4 4 1 1 2", "1 x"],
            [&[], &[]],
        ),
        (
            "contract-promises",
            Some(PROMISES),
            &["1 2 3", "3 2 1", "1", "", "1 2 3 4"],
            [&[], &[]],
        ),
        (
            "contract-order",
            Some(ORDER),
            &["", "7 7", "9223372036854775807 1", "-5 2", "1 2"],
            [&[], &[]],
        ),
        (
            "contract-formula",
            Some(FORMULA),
            &["9223372036854775807 2", "5", "1", "", "-1 -1"],
            [&[], &[]],
        ),
        (
            "contract-relation",
            Some(RELATION),
            &["3 1 2", "2 1", "1", "5 5"],
            [&[], &[]],
        ),
        (
            "contract-record",
            Some(RECORD),
            &["", "3 1 2", "1", "-5 2 1", "9223372036854775807 1", "2 2"],
            [&["top=slot3", "ensures slot=3", "ensures slot=1"], &[]],
        ),
        (
            "contract-typed-record",
            Some(TYPED_RECORD),
            &["", "1 2", "0", "3 3", "-4 9 1"],
            [&["ensures slot=2", "ensures slot=1"], &[]],
        ),
        (
            "contract-fused-record",
            Some(FUSED_RECORD),
            &["", "3 1 2", "0", "-4 2", HALF],
            [
                &["fusion=disabled regions=0"],
                &[
                    "fusion=selected regions=2",
                    "ensures slot=2",
                    "x=slot2, s=slot4",
                ],
            ],
        ),
        (
            "contract-input-field",
            Some(INPUT_FIELD),
            &["", "3 1 2", "-1"],
            [&["ensures slot=0", "xs=slot0, n=slot1"], &[]],
        ),
        (
            "contract-fused-sort",
            Some(FUSED_SORT),
            &["3 1 2", "1", "5 5 1", HALF],
            [
                &["cells needed until: slot0=end"],
                &["fusion=selected regions=1", "reason=whole-buffer-kernel"],
            ],
        ),
        (
            "contract-chained",
            Some(CHAINED),
            &["", "3 1 2", "-1", "5 5 5", HALF],
            [
                &["cells needed until: slot0=end slot1=stage"],
                &["fusion=selected"],
            ],
        ),
        (
            "contract-chained-fails",
            Some(CHAINED_FAILS),
            &["", "3 1 2", "0", HALF],
            [
                &["cells needed until: slot0=end slot1=stage"],
                &["fusion=selected regions=1"],
            ],
        ),
        (
            "contract-sorted",
            Some(SORTED),
            &[
                "",
                "0",
                "3 -1 3 9223372036854775807 -9223372036854775808 0",
                &large,
            ],
            [
                &[" sort kernel=fn0"],
                &["fusion=no-eligible-region", "reason=whole-buffer-kernel"],
            ],
        ),
    ];
    for &(name, source, inputs, dumps) in cases {
        let source_path = match source {
            Some(text) => {
                let path = root.join(format!("{backend}-{name}.tes"));
                fs::write(&path, text).unwrap();
                path
            }
            None => example.clone(),
        };
        // Contracts hold for single stages and for fused ones.
        let mut binaries = Vec::new();
        for (fused, expected) in [false, true].into_iter().zip(dumps) {
            let binary = root.join(format!("{backend}-{name}-{fused}"));
            let dump = root.join(format!("{backend}-{name}-{fused}.ssa"));
            let mut command = build(backend, &source_path, &binary, tools);
            if fused {
                command.arg("--native-fusion");
            }
            success(&command.arg("--dump-ssa").arg(&dump).output().unwrap());
            let explained = fs::read_to_string(&dump).unwrap();
            for text in expected.iter().chain(&["; contract: ensures slot="]) {
                assert!(
                    explained.contains(text),
                    "{name} fused={fused}: {text}\n{explained}"
                );
            }
            binaries.push((fused, binary));
        }
        let stock = root.join(format!("{backend}-{name}-stock"));
        success(
            &Command::new(TESSERA)
                .arg("build")
                .arg(&source_path)
                .args(["--backend", "rust", "-o"])
                .arg(&stock)
                .output()
                .unwrap(),
        );
        for input in inputs {
            for json in [false, true] {
                let mut reference = Command::new(TESSERA);
                reference.arg("run").arg(&source_path);
                let mut rust = Command::new(&stock);
                if json {
                    reference.arg("--json");
                    rust.arg("--json");
                }
                let expected = call(&mut reference, tools, input);
                let label = format!(
                    "{backend} {name} [{}] json={json}",
                    &input[..input.len().min(40)]
                );
                for (fused, binary) in &binaries {
<<<<<<< epoch (current)
                    let mut packaged = Command::new(binary);
                    if json {
                        packaged.arg("--json");
||||||| base
                    for reuse in ["0", "1"] {
                        let mut packaged = Command::new(binary);
                        packaged.env("TESSERA_NATIVE_REUSE", reuse);
                        if json {
                            packaged.arg("--json");
                        }
                        let actual = call(&mut packaged, tools, input);
                        assert_eq!(
                            (actual.status.code(), &actual.stdout, &actual.stderr),
                            (expected.status.code(), &expected.stdout, &expected.stderr),
                            "{label} fused={fused} reuse={reuse}",
                        );
=======
                    for reuse in ["0", "1"] {
                        let mut packaged = Command::new(binary);
                        packaged.env("TESSERA_NATIVE_REUSE", reuse);
                        if json {
                            packaged.arg("--json");
                        }
                        let actual = call(&mut packaged, tools, input);
                        if stopped_at_limit(&actual, &expected, json) {
                            continue;
                        }
                        assert_eq!(
                            (actual.status.code(), &actual.stdout, &actual.stderr),
                            (expected.status.code(), &expected.stdout, &expected.stderr),
                            "{label} fused={fused} reuse={reuse}",
                        );
>>>>>>> large-ints (workspace changes)
                    }
                    let actual = call(&mut packaged, tools, input);
                    assert_eq!(
                        (actual.status.code(), &actual.stdout, &actual.stderr),
                        (expected.status.code(), &expected.stdout, &expected.stderr),
                        "{label} fused={fused}",
                    );
                }
                let stock = call(&mut rust, tools, input);
                if stopped_at_limit(&stock, &expected, json) {
                    continue;
                }
                assert_eq!(
                    (stock.status.code(), &stock.stdout),
                    (expected.status.code(), &expected.stdout),
                    "stock {label}",
                );
                if json && !expected.status.success() {
                    let parsed = |bytes: &[u8]| -> serde_json::Value {
                        serde_json::from_slice(bytes).unwrap()
                    };
                    assert_eq!(
                        parsed(&stock.stderr),
                        parsed(&expected.stderr),
                        "stock {label}"
                    );
                }
            }
        }
    }

    // Arrays really are freed in the contracted program, but not the input,
    // which the promise reads.
    let mut chained = Command::new(root.join(format!("{backend}-contract-chained-false")));
    chained.env("TESSERA_NATIVE_ARRAY_STATS", "1");
    let chained = call(&mut chained, tools, "3 1 2");
    assert_eq!(chained.stdout, "⟨result: [3, 1, 2]⟩\n".as_bytes());
    let stats = String::from_utf8_lossy(&chained.stderr).into_owned();
    assert!(stats.contains("allocations=4 freed=3 "), "{stats}");

    // Negative controls: clauses without a build lowering are refused by
    // every backend before an executable is published, never dropped.
    let refusals: &[(&str, &str, &str)] = &[
        (
            "contract-scoped",
            "requires input length ≥ 3\nrequires first.input length ≥ 3\nensures first.result length = 3\nfirst(xs) ← xs → take 3\nf(xs) ← xs → sort → first\n",
            "contracts are not supported for composite programs",
        ),
        (
            "contract-real",
            "pub main(input)\n  spec\n    requires input nonempty\n    ensures result positive\n  ← sum input ÷ length input\n",
            "contract is not supported by CPU builds",
        ),
        (
            "contract-rank",
            "ensures result ∈ input\nf(xs) ← xs → sum\n",
            "contract is not supported by CPU builds",
        ),
    ];
    for &(name, source, diagnostic) in refusals {
        let source_path = root.join(format!("{backend}-{name}.tes"));
        fs::write(&source_path, source).unwrap();
        let interpreted = call(
            Command::new(TESSERA).arg("run").arg(&source_path),
            tools,
            "1 2 3",
        );
        assert!(interpreted.status.code().is_some(), "{name}");
        for (selected, mut command) in [
            (
                backend,
                build(
                    backend,
                    &source_path,
                    &root.join(format!("{backend}-{name}")),
                    tools,
                ),
            ),
            ("rust", {
                let mut stock = Command::new(TESSERA);
                stock
                    .arg("build")
                    .arg(&source_path)
                    .args(["--backend", "rust", "-o"])
                    .arg(root.join(format!("{backend}-{name}-stock")));
                stock
            }),
        ] {
            let refused = command.arg("--json").output().unwrap();
            let stderr = String::from_utf8_lossy(&refused.stderr);
            assert_eq!(
                refused.status.code(),
                Some(1),
                "{selected} {name}: {stderr}"
            );
            assert!(stderr.contains(diagnostic), "{selected} {name}: {stderr}");
            assert!(refused.stdout.is_empty(), "{selected} {name}");
        }
        assert!(!root.join(format!("{backend}-{name}")).exists());
        assert!(!root.join(format!("{backend}-{name}-stock")).exists());
    }
}
