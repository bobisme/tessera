//! When the array launcher frees cells, one program for each rule.
use super::*;

struct Case {
    name: &'static str,
    source: &'static str,
    dims: &'static str,
    /// Inputs that succeed, or fail in a checked stage.
    inputs: &'static [&'static str],
    /// The last read of each slot without fusion; `E` is the end.
    last: &'static str,
}

const CASES: &[Case] = &[
    Case {
        name: "chain",
        source: "main(x) : Vec Int n → Vec Int n ← ((x + x) + x) + x\n",
        dims: "",
        inputs: &["1 2 3", "", "4611686018427387904", "0 2305843009213693952"],
        last: "2 1 2 E",
    },
    // `y` is published, although a later stage is the last to read it.
    Case {
        name: "fields",
        source: "main(x) : Vec Int n → ⟨y: Vec Int n ∥ s: Int⟩ ←\n  y ← x + x\n  ⟨y: y ∥ s: sum ((y * y) * y)⟩\n",
        dims: "",
        inputs: &["1 2 3", "", "3037000500", "1 2097152"],
        last: "0 E 2 3 E",
    },
    // A view keeps the array of `y` after its own last read.
    Case {
        name: "views",
        source: "main(x) : Vec Int n → Int ←\n  y ← x + x\n  z ← y → take 2\n  w ← sum (y * y)\n  sum (z * z) + w\n",
        dims: "",
        inputs: &["1 2 3", "1", "3037000500 1"],
        last: "0 2 4 3 6 5 6 E",
    },
    Case {
        name: "flat views",
        source: "main(x) : Matrix Int m n → Vec Int _ ←\n  y ← x + x\n  (y → flatten) + ((y * y) → flatten)\n",
        dims: "m=2,n=2",
        inputs: &["1 2 3 4", "1 2 3 3037000500"],
        last: "0 2 4 3 4 E",
    },
    // All inputs share an array, which lives until the last is read.
    Case {
        name: "inputs",
        source: "main(a,b,c) : Vec Int n × Vec Int n × Vec Int m → Vec Int n ← ((a + a) + b) * sum(c)\n",
        dims: "n=2,m=3",
        inputs: &["1 2 3 4 5 6 7", "1 2 3 4 5 9223372036854775807 7"],
        last: "2 3 4 3 5 5 E",
    },
    // Two results of one kernel.
    Case {
        name: "results",
        source: "main(x,y) : Vec F64 n × Vec F64 n → ⟨a: Vec F64 n ∥ b: Vec F64 n⟩ ←\n  l ← sum ((x * y) * y)\n  ⟨a: grad(l, x) + 1 ∥ b: grad(l, y) * 2⟩\n",
        dims: "n=2",
        inputs: &["1 2 3 4", "1e200 1 1e200 1"],
        last: "4 4 4 3 3 7 6 E 9 9 E",
    },
    // Every item reads `k`, and so does a block that fails and runs again.
    Case {
        name: "map",
        source: "main(x,y) : Matrix F64 m 2 × Vec F64 2 → Matrix F64 m 2 ←\n  k ← y + y\n  mapRows(r ↦ (r * k) * sum(k), x) * 2\n",
        dims: "m=6",
        inputs: &[
            "1 2 3 4 5 6 7 8 9 10 11 12 1 2",
            "1 2 3 4 5 6 7 8 1e308 10 1e308 12 1 2",
        ],
        last: "6 1 6 6 6 6 6 8 8 E",
    },
    // With fusion, matrices of different shapes fall back to single stages.
    Case {
        name: "fallback",
        source: "main(x,y) : Vec Int n × Matrix Int m n → Matrix Int m n ← ((x + x) * x) + y\n",
        dims: "m=2,n=3",
        inputs: &[
            "1 2 3 10 20 30 40 50 60",
            "1 2 9223372036854775807 0 0 0 0 0 0",
        ],
        last: "2 3 2 3 E",
    },
    // The promise compares with the input after the last stage.
    Case {
        name: "contract",
        source: "pub main(input)\n  spec\n    ensures permutationOf(result, input)\n  ← ((input + input) + input) - (input + input)\n",
        dims: "",
        inputs: &["3 1 2", ""],
        last: "E 1 3 3 E",
    },
    Case {
        name: "broken contract",
        source: "pub main(input)\n  spec\n    ensures permutationOf(result, input)\n  ← ((input + input) + input) - input\n",
        dims: "",
        inputs: &["3 1 2", ""],
        last: "E 1 2 E",
    },
];

fn counter(stderr: &str, name: &str) -> usize {
    let found = stderr.split_once(&format!(" {name}="));
    let (_, rest) = found.unwrap_or_else(|| panic!("{name}: {stderr}"));
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next().unwrap();
    digits.parse().unwrap()
}

#[test]
fn cells_are_freed_after_their_last_read_and_never_before() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    for case in CASES {
        let name = case.name;
        let root = dir.path().join(name.replace(' ', "-"));
        fs::create_dir(&root).unwrap();
        let entry = root.join("main.tes");
        // An I64 stops in the reference as well.
        fs::write(&entry, case.source.replace("Int", "I64")).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        for fuse in [false, true] {
            linked
                .with_native_launcher(fuse, false, |_, launcher, _| {
                    let program = array_wire::Array::decode(&launcher.bytes).unwrap();
                    let last = lifetimes::last_reads(&program);
                    let last = last.iter().map(|&last| match last {
                        lifetimes::END => "E".to_owned(),
                        last => last.to_string(),
                    });
                    let last = last.collect::<Vec<_>>().join(" ");
                    if !fuse {
                        assert_eq!(last, case.last, "{name}");
                    }
                })
                .unwrap();
            let root = root.join(if fuse { "fused" } else { "ordered" });
            fs::create_dir(&root).unwrap();
            for executable in application(&root, &launcher, &linked, helper.as_ref(), fuse) {
                for input in case.inputs {
                    let run = |lifetimes: &str| {
                        let mut command = Command::new(&executable);
                        if !case.dims.is_empty() {
                            command.args(["--dims", case.dims]);
                        }
                        command.env("TESSERA_TEST_ARRAY_LIFETIMES", lifetimes);
                        command.env("TESSERA_NATIVE_ARRAY_STATS", "1");
                        let output = invoke(&mut command, input.as_bytes());
                        let text = |bytes| String::from_utf8(bytes).unwrap();
                        (
                            output.status.code(),
                            text(output.stdout),
                            text(output.stderr),
                        )
                    };
                    let label = format!("{name} fuse={fuse} [{input}]");
                    let expected = reference(&linked, case.dims, input);
                    let (freed, kept, early) = (run(""), run("never"), run("early"));
                    let Ok(value) = expected else {
                        // The message is the same whatever is freed. An array
                        // that is gone too early stops the program before.
                        let message = expected.unwrap_err();
                        assert!(freed.2.contains(&message), "{label}: {freed:?} {message}");
                        assert_eq!(freed, kept, "{label}");
                        assert_eq!((early.0, early.1.as_str()), (Some(1), ""), "{label}");
                        continue;
                    };
                    assert_eq!(freed.0, Some(0), "{label}: {freed:?}");
                    assert_eq!(freed.1, format!("{value}\n"), "{label}");
                    assert_eq!(kept.1, freed.1, "{label}");
                    // Never a wrong value, but the launcher's own error.
                    assert_eq!((early.0, early.1.as_str()), (Some(1), ""), "{label}");
                    assert!(
                        early.2.contains("invalid private array kernel reply"),
                        "{label}: {early:?}"
                    );
                    assert_eq!(counter(&kept.2, "freed"), 0, "{label}");
                    assert_eq!(
                        counter(&kept.2, "allocations"),
                        counter(&freed.2, "allocations")
                    );
                    // One fused region may leave only what is published.
                    if !fuse {
                        assert!(counter(&freed.2, "freed") > 0, "{label}: {}", freed.2);
                        let retained = |run: &str| counter(run, "retained_bytes");
                        let empty = input.is_empty();
                        assert!(empty || retained(&freed.2) < retained(&kept.2), "{label}");
                    }
                }
            }
        }
    }
}

/// What the interpreter prints, or the message of its failure.
fn reference(linked: &Linked, dims: &str, input: &str) -> Result<String, String> {
    let program = linked.composite_program().unwrap();
    let words = input.split_whitespace();
    let result = if input.contains('e') || !program_is_integer(linked) {
        let cells: Vec<f64> = words.map(|word| word.parse().unwrap()).collect();
        program.run_real_with_failure(&cells, dims, false)
    } else {
        let cells: Vec<i64> = words.map(|word| word.parse().unwrap()).collect();
        if dims.is_empty() {
            program.run_with_failure(&cells, false)
        } else {
            program.run_dims_with_failure(&cells, dims, false)
        }
    };
    result.map_err(|failure| linked.execution_failure(failure).message)
}

fn program_is_integer(linked: &Linked) -> bool {
    linked
        .with_native_launcher(false, false, |_, launcher, _| {
            let program = array_wire::Array::decode(&launcher.bytes).unwrap();
            matches!(
                program.element,
                crate::native_ssa::launcher::wire::Kind::I64
            )
        })
        .unwrap()
}

/// An array of 100,000 cells follows another; only two exist at a time.
#[test]
fn the_peak_does_not_grow_with_the_number_of_steps() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    let input = "1 ".repeat(100_000);
    let mut peaks = vec![];
    for steps in [2, 12] {
        let root = dir.path().join(steps.to_string());
        fs::create_dir(&root).unwrap();
        let entry = root.join("main.tes");
        let body = (0..steps).fold("x".to_owned(), |body, _| {
            format!("({body} → lagDiff 1 → abs)")
        });
        fs::write(&entry, format!("main(x) ← sum {body}\n")).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        for executable in application(&root, &launcher, &linked, helper.as_ref(), false) {
            let mut command = Command::new(&executable);
            command.env("TESSERA_NATIVE_ARRAY_STATS", "1");
            let output = invoke(&mut command, input.as_bytes());
            assert!(output.status.success(), "{output:?}");
            peaks.push(counter(
                &String::from_utf8(output.stderr).unwrap(),
                "peak_bytes",
            ));
        }
    }
    // The input may have room for a few more cells than it holds.
    assert!(
        peaks
            .iter()
            .all(|&peak| (1_600_000..=1_900_000).contains(&peak)),
        "{peaks:?}"
    );
}
