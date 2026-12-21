use super::{TESSERA, call, fs, success};
use std::{path::Path, process::Command};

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
    for &(name, source, inputs) in cases {
        let source_path = root.join(format!("{name}.tes"));
        let binary = root.join(format!("{backend}-{name}"));
        fs::write(&source_path, source).unwrap();
        success(
            &build(backend, &source_path, &binary, tools)
                .output()
                .unwrap(),
        );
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
                assert_eq!(
                    (actual.status.code(), actual.stdout, actual.stderr),
                    (expected.status.code(), expected.stdout, expected.stderr),
                    "{backend} {name} {input} (json={json})",
                );
            }
        }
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
