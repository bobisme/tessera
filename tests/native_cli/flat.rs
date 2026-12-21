use super::{TESSERA, call, fs, success};
use std::{path::Path, process::Command};

const TABLE_OPERATIONS: &[(&str, &str, &[&str])] = &[
    (
        "integer-map-equal",
        "main(left, right) : Map Int Int × Map Int Int → Bool ← left = right\n",
        &[
            "[[],[]]",
            "[[],[[1,0]]]",
            "[[[7,1],[-3,4],[7,2]],[[-3,4],[7,2]]]",
            "[[[7,1],[-3,4]],[[-3,4],[7,2]]]",
            "[[[7,1],[-3,4]],[[-4,4],[7,1]]]",
            "[[[9223372036854775807,-9223372036854775808],[-9223372036854775808,0]],[[-9223372036854775808,0],[9223372036854775807,-9223372036854775808]]]",
        ],
    ),
    (
        "integer-set-unequal",
        "main(left, right) : Set Int × Set Int → Bool ← left ≠ right\n",
        &[
            "[[],[]]",
            "[[7,-3,7],[-3,7]]",
            "[[7,-3],[-3,8]]",
            "[[-9223372036854775808,9223372036854775807],[-9223372036854775808]]",
        ],
    ),
    (
        "integer-frequency-order",
        "main(xs) : Seq Int → Map Int Int ← frequencies(xs)\n",
        &[
            "[[]]",
            "[[7,2,7,-4,2,7]]",
            "[[9223372036854775807,0,-9223372036854775808,0,9223372036854775807]]",
        ],
    ),
    (
        "integer-frequency-equality",
        "main(left, right) : Seq Int × Seq Int → Bool ← frequencies(left) = frequencies(right)\n",
        &["[[],[]]", "[[7,2,7], [2,7,7]]", "[[7,2,7], [2,7,2]]"],
    ),
    (
        "integer-frequency-lookup",
        "main(xs, key) : Seq Int × Int → Int ← mapGet(key, frequencies(xs))\n",
        &["[[],0]", "[[7,-4,7],0]", "[[7,-4,7],7]"],
    ),
];

const SEQUENCE_OPERATIONS: &[(&str, &str, &[&str])] = &[
    (
        "flat-literal",
        "main(x) : Int → Seq Int ← [1, x, -3]\n",
        &["0", "-9223372036854775808", "1 2", "x"],
    ),
    (
        "flat-captured-map",
        "main(xs, delta) : Seq Int × Int → Seq Int ← map(x ↦ x + delta, xs)\n",
        &["[[],1]", "[[1,2,3],-4]", "[[0,1],9223372036854775807]"],
    ),
    (
        "flat-scan",
        "use std.seq as seq\nmain(xs) : Seq Int → Seq Int ← seq.scanAfter((total, x) ↦ total + x, 100, xs)\n",
        &[
            "[[]]",
            "[[1,2,3]]",
            "[[9223372036854775807,1]]",
            "[[1,9223372036854775807,-1]]",
        ],
    ),
    (
        "flat-scan-seed",
        "use std.seq as seq\nmain(xs) : Seq Int → Seq Int ← seq.scanWithSeed((total, x) ↦ total + x, 100, xs)\n",
        &["[[]]", "[[1,2,3]]", "[[9223372036854775807]]"],
    ),
    (
        "flat-append",
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.append(xs, ys)\n",
        &[
            "[[],[]]",
            "[[1,2],[]]",
            "[[],[3]]",
            "[[1,2],[3,-9223372036854775808]]",
            "[[1],[true]]",
        ],
    ),
    (
        "flat-concat",
        "use std.seq as seq\nparts(a, b) : Seq Int × Seq Int → Seq (Seq Int) ← [a, b, a]\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.concat(parts(xs, ys))\n",
        &["[[],[]]", "[[1,2],[3]]", "[[],[7]]"],
    ),
    (
        "flat-concat-callback",
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.concat(map(x ↦ if quotient(12, x) > 3 then xs else ys, xs))\n",
        &["[[],[9]]", "[[1,6],[9]]", "[[1,0,6],[9]]"],
    ),
    (
        "flat-map-indexed",
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → Seq Int ← seq.mapIndexed((i, x) ↦ if i = k then 9 else i × 10 + x, xs)\n",
        &[
            "[[],0]",
            "[[5,6,7],1]",
            "[[5,6,7],-1]",
            "[[0,9223372036854775807],0]",
        ],
    ),
];

pub(super) fn verify(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &impl Fn(&str, &Path, &Path, &Path) -> Command,
) {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "flat-get",
            "use std.seq (get as lookup)\nmain(xs, i) : Seq Int × Int → Option Int ← lookup(i, xs)\n",
            &[
                "[[],0]",
                "[[7,-3],1]",
                "[[7,-3],-1]",
                "[[7,-3],9223372036854775807]",
            ],
        ),
        (
            "flat-index",
            "main(xs, i) : Seq Int × Int → Int ← xs[i]\n",
            &[
                "[[],0]",
                "[[7,-3],0]",
                "[[7,-3],1]",
                "[[7,-3],2]",
                "[[7,-3],-1]",
                "[[7,-3],-9223372036854775808]",
                "[[7,-3],9223372036854775807]",
                "[[7,\"wrong\"],0]",
                "[[7,3],0.0]",
                "[[7,3]]",
                "[[7],0] trailing",
                "[]",
                "{}",
            ],
        ),
        (
            "flat-map",
            "step(x) : Int → Int ← if x < 0 then quotient(1, x + 1) else x + 1\nmain(xs) : Seq Int → Seq Int ← map(step, xs)\n",
            &[
                "[[]]",
                "[[1,2,3]]",
                "[[0,-1,9223372036854775807]]",
                "[[0,9223372036854775807,-1]]",
            ],
        ),
        (
            "flat-fold",
            "main(xs, seed) : Seq Int × Int → Int ← fold((state, item) ↦ state × 10 + item, seed, xs)\n",
            &[
                "[[],9]",
                "[[1,2,3],0]",
                "[[2,1,3],0]",
                "[[1],9223372036854775807]",
            ],
        ),
        (
            "flat-map-entries",
            "main(rows) : Seq (Int, Int) → Seq (Int, Int) ← mapEntries(mapFromEntries(rows))\n",
            &[
                "[[]]",
                "[[[7,23],[-3,4],[7,5]]]",
                "[[[1,2,3]]]",
                "[[[1,false]]]",
            ],
        ),
        (
            "flat-map-reinsert",
            "main(table, key) : Map Int Int × Int → Map Int Int ← mapInsert(key, 99, mapRemove(key, table))\n",
            &[
                "[[],7]",
                "[[[7,23],[-3,4],[7,5]],7]",
                "[[[7,23],[-3,4]],2]",
                "[[[7,23],[-3,null]],2]",
            ],
        ),
        (
            "flat-map-lookup",
            "main(table, key) : Map Int Int × Int → Int ← mapGet(key, table)\n",
            &["[[],7]", "[[[7,23],[-3,4],[7,5]],7]", "[[[7,23],[-3,4]],2]"],
        ),
        (
            "flat-set",
            "main(items, key) : Set Int × Int → Set Int ← setInsert(key, setRemove(key, items))\n",
            &[
                "[[],7]",
                "[[7,-3,7,2],7]",
                "[[7,-3,2],4]",
                "[[7,\"wrong\"],0]",
            ],
        ),
        (
            "flat-sort",
            "main(table) : Map Int Int → String ← serializeSorted(table)\n",
            &["[[]]", "[[[7,23],[-3,4],[7,5]]]"],
        ),
        (
            "flat-unicode",
            "use std.text (lower)\nmain(table, text) : Map Int Int × String → Int ← length(lower(text)) + length(table)\n",
            &[r#"[[],""]"#, r#"[[[7,23]],"AΣ İ AΣA"]"#],
        ),
    ];
    let flat = cases.iter().map(|case| (case, false));
    let compared = SEQUENCE_OPERATIONS
        .iter()
        .chain(TABLE_OPERATIONS)
        .map(|case| (case, true));
    for (&(name, source, inputs), compare_stock) in flat.chain(compared) {
        let source_path = root.join(format!("{name}.tes"));
        let binary = root.join(format!("{backend}-{name}"));
        fs::write(&source_path, source).unwrap();
        success(
            &build(backend, &source_path, &binary, tools)
                .output()
                .unwrap(),
        );
        let stock = compare_stock.then(|| {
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
            stock
        });
        for input in inputs {
            for json in [false, true] {
                let mut reference = Command::new(TESSERA);
                reference.arg("run").arg(&source_path);
                let mut artifact = Command::new(&binary);
                if json {
                    reference.arg("--json");
                    artifact.arg("--json");
                }
                let expected = call(&mut reference, tools, input);
                let actual = call(&mut artifact, tools, input);
                if let Some(stock) = &stock {
                    let mut command = Command::new(stock);
                    if json {
                        command.arg("--json");
                    }
                    let result = call(&mut command, tools, input);
                    assert_eq!(
                        (result.status.code(), &result.stdout),
                        (expected.status.code(), &expected.stdout),
                        "stock {name} {input} (json={json})",
                    );
                    if json && !expected.status.success() {
                        let diagnostic = |output: &[u8]| -> serde_json::Value {
                            serde_json::from_slice(output).unwrap()
                        };
                        assert_eq!(
                            diagnostic(&result.stderr),
                            diagnostic(&expected.stderr),
                            "stock {name} {input}",
                        );
                    } else {
                        // Stock text locates some arithmetic failures with a
                        // `line N: ` prefix; the JSON check pins provenance.
                        let mut text = String::from_utf8(result.stderr).unwrap();
                        if SEQUENCE_OPERATIONS.iter().any(|case| case.0 == name)
                            && let Some((line, rest)) =
                                text.strip_prefix("line ").and_then(|t| t.split_once(": "))
                            && line.parse::<usize>().is_ok()
                        {
                            text = rest.to_owned();
                        }
                        assert_eq!(text.as_bytes(), expected.stderr, "stock {name} {input}");
                    }
                }
                assert_eq!(
                    (actual.status.code(), actual.stdout, actual.stderr),
                    (expected.status.code(), expected.stdout, expected.stderr),
                    "{backend} {name} {input} (json={json})",
                );
            }
        }
    }

    // Nested and structured collection values still refuse before any
    // artifact is published; the fused concatSeq operand is the exception.
    for (name, source, fragment) in [
        (
            "flat-nested-length",
            "main(xs) : Seq Int → Int ← length(map(x ↦ xs, xs))\n",
            "nested Seq Int values are admitted only as the single operand of concatSeq",
        ),
        (
            "flat-nested-result",
            "use std.seq as seq\nmain(xs, w) : Seq Int × Int → Result (Seq (Seq Int)) Int ← seq.windows(w, xs)\n",
            "unsupported packaged flat collection boundary type",
        ),
        (
            "flat-product-result",
            "use std.seq as seq\nmain(xs) : Seq Int → (Seq Int, Seq Int) ← seq.partition(x ↦ x > 0, xs)\n",
            "the flat launcher requires one result value",
        ),
        (
            "flat-variant-sequence",
            "use std.seq as seq\nmain(xs, k) : Seq Int × Int → Seq Int ←\n  match seq.set(k, 9, xs)\n    Some(items) → items\n    None() → []\n",
            "unsupported native aggregate leaf",
        ),
    ] {
        let source_path = root.join(format!("{name}.tes"));
        let binary = root.join(format!("{backend}-{name}"));
        fs::write(&source_path, source).unwrap();
        let refused = build(backend, &source_path, &binary, tools)
            .arg("--json")
            .output()
            .unwrap();
        let diagnostic: serde_json::Value = serde_json::from_slice(&refused.stderr)
            .unwrap_or_else(|_| panic!("{name}: {refused:?}"));
        assert_eq!(refused.status.code(), Some(1), "{name}: {refused:?}");
        assert!(refused.stdout.is_empty() && !binary.exists(), "{name}");
        assert_eq!(
            diagnostic["class"], "unsupported_target",
            "{name}: {diagnostic}"
        );
        assert!(
            diagnostic["message"].as_str().unwrap().contains(fragment),
            "{name}: {diagnostic}"
        );
    }

    // A package requirement without the capability must not select a
    // different compiler or even start an application link.
    let current = root.join("requirement.json");
    let runtime = root.join("runtime");
    let mut requirement: serde_json::Value =
        serde_json::from_slice(&fs::read(&current).unwrap()).unwrap();
    let manifest_name = "runtime-manifest.json";
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(runtime.join(manifest_name)).unwrap()).unwrap();
    assert_eq!(manifest["identity"], requirement["identity"]);
    let features = requirement["identity"]["features"].as_array_mut().unwrap();
    assert!(features.iter().any(|feature| feature == "flat-collections"));
    features.retain(|feature| feature != "flat-collections");
    let missing = root.join("without-flat.json");
    fs::write(&missing, requirement.to_string()).unwrap();
    let stale = root.join(format!("{backend}-stale-runtime"));
    fs::create_dir(&stale).unwrap();
    for component in manifest["components"].as_object().unwrap().values() {
        let file = component["file"].as_str().unwrap();
        fs::hard_link(runtime.join(file), stale.join(file)).unwrap();
    }
    manifest["identity"]["features"] = requirement["identity"]["features"].clone();
    fs::write(stale.join(manifest_name), manifest.to_string()).unwrap();

    let output = root.join(format!("{backend}-flat-missing"));
    for (directory, request, diagnostic) in [
        (&runtime, &missing, "does not advertise flat collections"),
        (&stale, &current, "runtime features mismatch"),
    ] {
        let failed = Command::new(TESSERA)
            .arg("build")
            .arg(root.join("flat-get.tes"))
            .args(["--backend", backend, "--runtime-dir"])
            .arg(directory)
            .arg("--runtime-requirement")
            .arg(request)
            .arg("-o")
            .arg(&output)
            .env("PATH", tools)
            .output()
            .unwrap();
        assert!(!failed.status.success() && !output.exists());
        assert!(
            String::from_utf8_lossy(&failed.stderr).contains(diagnostic),
            "{failed:?}"
        );
    }
}
