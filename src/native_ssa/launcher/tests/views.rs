use super::*;

#[test]
fn explanations_show_view_actions_and_fusion_barriers() {
    let dir = tempfile::tempdir().unwrap();
    for (name, source, kind) in [
        (
            "flatten",
            "main(x) : Matrix Int m n → Vec Int _ ← x → flatten\n",
            "flatten-view",
        ),
        (
            "reshape",
            "main(x) : Matrix Int m n → Matrix Int n m ← x → reshape [n,m]\n",
            "reshape-view",
        ),
        (
            "slice",
            "main(x) : Matrix Int m n → Matrix Int m 2 ← x → sliceAxis 1 1 3\n",
            "slice-view",
        ),
        ("take", "main(xs) ← xs → take 2 → sum\n", "take-view"),
    ] {
        let entry = dir.path().join(format!("{name}.tes"));
        fs::write(&entry, source).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        linked
            .with_native_launcher(true, true, |module, launcher, barriers| {
                let mut explanation = String::new();
                launcher
                    .explain(module, true, barriers, &mut explanation)
                    .unwrap();
                assert!(
                    explanation.contains(&format!("{kind} source-slot=")),
                    "{explanation}"
                );
                assert!(
                    explanation.contains(&format!("reason={kind}")),
                    "{explanation}"
                );
                assert!(
                    explanation.contains("runtime-reuse=refused reason=Unsupported"),
                    "{explanation}"
                );
            })
            .unwrap();
    }
}

#[test]
fn take_metadata_is_strict_and_the_emitted_view_copies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(xs) ← (xs → take 2) + (xs → take 2 → take 1 → sum)\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(false, false, |_, launcher, _| {
            let program = array_wire::Array::decode(&launcher.bytes).unwrap();
            let takes = program
                .boundaries
                .iter()
                .filter_map(|boundary| boundary.stage.as_ref())
                .filter(|stage| matches!(stage.action, array_wire::Action::Take))
                .map(|stage| {
                    let site = stage.shape_error.as_ref().unwrap();
                    assert_eq!(site.operation, "take");
                    assert!(site.before.ends_with("got "), "{}", site.before);
                    assert!(stage.operands.is_empty() && stage.arithmetic.is_empty());
                    (stage.index, stage.count.unwrap(), site.after)
                })
                .collect::<Vec<_>>();
            assert_eq!(
                takes,
                [
                    (0, 2, " (from %0)"),
                    (0, 2, " (from %0)"),
                    (2, 1, " (from %2)")
                ]
            );
            // The 8-byte prefix follows the action, source slot and a zero
            // operand count. A nonzero operand count or a truncated prefix
            // must not decode.
            let mut pattern = vec![array_wire::Action::Take as u8, 0, 0, 0, 0, 0];
            pattern.extend_from_slice(&2u64.to_le_bytes());
            let at = launcher
                .bytes
                .windows(pattern.len())
                .position(|w| w == pattern)
                .unwrap();
            let mut operands = launcher.bytes.clone();
            operands[at + 5] = 1;
            assert!(array_wire::Array::decode(&operands).is_none());
            let mut truncated = launcher.bytes.clone();
            truncated.truncate(at + 9);
            assert!(array_wire::Array::decode(&truncated).is_none());
            let mut action_only = launcher.bytes.clone();
            action_only[at] = 0xff;
            assert!(array_wire::Array::decode(&action_only).is_none());
        })
        .unwrap();
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let launcher = distribution_launcher(dir.path());
    let reference = linked.composite_program().unwrap();
    for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
        for input in [&b"1 2 3"[..], b"1", b"", b"9223372036854775807 0 5"] {
            let mut command = Command::new(&executable);
            command.arg("--json");
            command.env("TESSERA_TEST_ARRAY_ALLOCATIONS", "1");
            let output = invoke(&mut command, input);
            let xs = std::str::from_utf8(input)
                .unwrap()
                .split_whitespace()
                .map(|word| word.parse().unwrap())
                .collect::<Vec<i64>>();
            let staging = String::from_utf8_lossy(&output.stderr)
                .lines()
                .filter(|line| line.starts_with("array staging: "))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            match reference.run_with_failure(&xs, false) {
                Ok(expected) => {
                    assert!(output.status.success(), "{output:?}");
                    assert_eq!(output.stdout, format!("{expected}\n").as_bytes());
                    // Only the pointwise result is staged; takes are views.
                    assert_eq!(staging, ["array staging: 2"], "{output:?}");
                }
                Err(expected) => {
                    assert_eq!(output.status.code(), Some(1), "{output:?}");
                    assert!(output.stdout.is_empty());
                    let json = String::from_utf8_lossy(&output.stderr)
                        .lines()
                        .filter(|line| !line.starts_with("array staging: "))
                        .collect::<String>();
                    let failure: serde_json::Value = serde_json::from_str(&json).unwrap();
                    let expected = linked.execution_failure(expected);
                    assert_eq!(failure["message"], expected.message);
                    assert_eq!(failure["operation"], expected.operation.unwrap());
                    if expected.class == FailureClass::Bounds {
                        // Short inputs fail at the first take, before staging.
                        assert_eq!(failure["class"], "bounds");
                        assert_eq!(failure["counts"]["observed"], input.len().min(1));
                        assert_eq!(failure["counts"]["permitted"], 2);
                    } else {
                        assert_eq!(failure["class"], "arithmetic");
                    }
                    let staged = usize::from(expected.class != FailureClass::Bounds);
                    assert_eq!(staging.len(), staged, "{output:?}");
                }
            }
        }
    }
}

#[test]
fn emitted_reshape_and_slice_views_match_interpreter() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    let cases: &[(&str, &str, &[i64], Option<usize>)] = &[
        (
            "main(x) : Matrix Int m n → Matrix Int n m ← x → reshape [n,m]\n",
            "m=2,n=3",
            &[1, 2, 3, 4, 5, 6],
            Some(0),
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int _ 1 ← x → reshape [m*n,1]\n",
            "m=2,n=3",
            &[1, 2, 3, 4, 5, 6],
            Some(0),
        ),
        (
            "pack(x) : Vec Int local → Matrix Int local 1 ← x → reshape [local,1]\nmain(x) : Matrix Int m 2 → Matrix Int _ 1 ← pack(x → flatten)\n",
            "m=2",
            &[1, 2, 3, 4],
            Some(0),
        ),
        (
            "main(x) : Vec Int n → Matrix Int 2 _ ← x → reshape [2,_]\n",
            "",
            &[1, 2, 3],
            None,
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int 2 n ← x → sliceAxis 0 1 3\n",
            "m=4,n=2",
            &[1, 2, 3, 4, 5, 6, 7, 8],
            Some(0),
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int m 2 ← x → sliceAxis 1 1 3\n",
            "m=2,n=4",
            &[1, 2, 3, 4, 5, 6, 7, 8],
            Some(1),
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int 2 n ←\n  y ← x → sliceAxis 0 1 3\n  y + y\n",
            "m=4,n=2",
            &[1, 2, 3, 4, 5, 6, 7, 8],
            Some(1),
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int m 2 ←\n  y ← x → sliceAxis 1 1 3\n  y + y\n",
            "m=2,n=4",
            &[1, 2, 3, 4, 5, 6, 7, 8],
            Some(2),
        ),
        (
            "main(x) : Matrix Int m n → Vec Int _ ← x → sliceAxis 0 1 3 → sliceAxis 1 1 3 → flatten\n",
            "m=4,n=4",
            &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            Some(1),
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int 2 n ← x → sliceAxis 0 1 3\n",
            "m=1,n=2",
            &[1, 2],
            None,
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int 2 n ←\n  y ← x * x\n  y → sliceAxis 0 0 2\n",
            "m=1,n=1",
            &[i64::MAX],
            None,
        ),
        (
            "main(x) : Matrix Int m n → Matrix Int n _ ← x → reshape [n,_]\n",
            "m=2,n=0",
            &[],
            None,
        ),
    ];
    for (index, (source, dims, input, staging)) in cases.iter().enumerate() {
        let root = dir.path().join(format!("case-{index}"));
        fs::create_dir(&root).unwrap();
        let entry = root.join("main.tes");
        fs::write(&entry, source).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let program = linked.composite_program().unwrap();
        let expected = program
            .run_dims_with_failure(input, dims, false)
            .map_err(|failure| linked.execution_failure(failure));
        let text = input
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        for executable in application(&root, &launcher, &linked, helper.as_ref(), false) {
            let mut command = Command::new(&executable);
            command.arg("--json");
            if !dims.is_empty() {
                command.args(["--dims", dims]);
            }
            command.env("TESSERA_NATIVE_REUSE", "1");
            command.env("TESSERA_NATIVE_REUSE_STATS", "1");
            command.env("TESSERA_TEST_ARRAY_ALLOCATIONS", "1");
            let actual = invoke(&mut command, text.as_bytes());
            match &expected {
                Ok(value) => {
                    assert!(actual.status.success(), "{actual:?}");
                    assert_eq!(actual.stdout, format!("{value}\n").as_bytes());
                    let stderr = String::from_utf8_lossy(&actual.stderr);
                    assert!(
                        stderr.contains("native-array-reuse refused=Unsupported"),
                        "{stderr}"
                    );
                    assert!(stderr.contains("reuses=0"), "{stderr}");
                    assert_eq!(
                        stderr
                            .lines()
                            .filter(|line| line.starts_with("array staging: "))
                            .count(),
                        staging.unwrap()
                    );
                }
                Err(failure) => {
                    assert_eq!(actual.status.code(), Some(1), "{actual:?}");
                    assert!(actual.stdout.is_empty());
                    let stderr = String::from_utf8_lossy(&actual.stderr);
                    let diagnostic = stderr
                        .split_inclusive('\n')
                        .filter(|line| !line.starts_with("array staging: "))
                        .collect::<String>();
                    assert_eq!(
                        serde_json::from_str::<serde_json::Value>(&diagnostic).unwrap(),
                        serde_json::json!(failure)
                    );
                }
            }
        }
    }
}

#[test]
fn fused_slice_reads_logical_values_without_reusing_shared_roots() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x) : Matrix Int m n → Matrix Int m 2 ←\n  y ← x → sliceAxis 1 1 3\n  (y + y) * y\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(true, false, |_, launcher, _| {
            let program = array_wire::Array::decode(&launcher.bytes).unwrap();
            assert!(!program.fusions.is_empty());
        })
        .unwrap();
    let launcher = distribution_launcher(dir.path());
    for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), true) {
        let mut command = Command::new(&executable);
        command.args(["--dims", "m=2,n=4"]);
        command.env("TESSERA_NATIVE_REUSE", "1");
        command.env("TESSERA_NATIVE_REUSE_STATS", "1");
        let output = invoke(&mut command, b"1 2 3 4 5 6 7 8");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, "⟨result: [[8, 18], [72, 98]]⟩\n".as_bytes());
        let stats = String::from_utf8_lossy(&output.stderr);
        assert!(stats.contains("refused=FusionMetadata"), "{stats}");
        assert!(stats.contains("reuses=0"), "{stats}");
    }
}

#[test]
fn emitted_floating_slice_reshape_matches_reference() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    for ty in ["F32", "Real"] {
        let root = dir.path().join(ty);
        fs::create_dir(&root).unwrap();
        let entry = root.join("main.tes");
        fs::write(&entry, format!("main(x) : Matrix {ty} m n → Matrix {ty} 2 _ ← x → sliceAxis 1 1 3 → reshape [2,_]\n")).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let reference = linked.composite_program().unwrap();
        let expected = if ty == "F32" {
            reference.run_f32_with_failure(&[1.0, -0.0, 3.5, 4.0, 5.0, 6.0], "m=2,n=3", false)
        } else {
            reference.run_real_with_failure(&[1.0, -0.0, 3.5, 4.0, 5.0, 6.0], "m=2,n=3", false)
        }
        .unwrap();
        for executable in application(&root, &launcher, &linked, helper.as_ref(), false) {
            let mut command = Command::new(&executable);
            command.args(["--dims", "m=2,n=3"]);
            command.env("TESSERA_NATIVE_REUSE", "1");
            command.env("TESSERA_NATIVE_REUSE_STATS", "1");
            let output = invoke(&mut command, b"1 -0 3.5 4 5 6");
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, format!("{expected}\n").as_bytes());
            let stats = String::from_utf8_lossy(&output.stderr);
            assert!(stats.contains("allocations=1 reuses=0"), "{stats}");
        }
    }
}

#[test]
fn executable_flatten_views_keep_shared_roots_and_staging() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = "main(x) : Matrix Int m n → Vec Int _ ← (x → flatten) + (x → flatten)\n";
    let entry = dir.path().join("main.tes");
    fs::write(&entry, source).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(false, false, |_, launcher, _| {
            let program = array_wire::Array::decode(&launcher.bytes).unwrap();
            assert!(program.boundaries.iter().any(|boundary| matches!(
                boundary.stage.as_ref().map(|stage| stage.action),
                Some(array_wire::Action::Flatten)
            )));
            assert!(matches!(
                reuse::plan(&program),
                Err(reuse::Refusal::Unsupported)
            ));
        })
        .unwrap();
    let launcher = distribution_launcher(dir.path());
    for fused in [false, true] {
        let root = dir.path().join(if fused { "fused" } else { "ordered" });
        fs::create_dir(&root).unwrap();
        for executable in application(&root, &launcher, &linked, helper.as_ref(), fused) {
            let mut command = Command::new(&executable);
            command.args(["--dims", "m=2,n=3"]);
            command.env("TESSERA_TEST_ARRAY_ALLOCATIONS", "1");
            let output = invoke(&mut command, b"1 2 3 4 5 6");
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, "⟨result: [2, 4, 6, 8, 10, 12]⟩\n".as_bytes());
            assert_eq!(
                String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .filter(|line| line.starts_with("array staging: "))
                    .count(),
                1
            );
            let mut with_reuse = Command::new(&executable);
            with_reuse.args(["--dims", "m=2,n=3"]);
            with_reuse.env("TESSERA_NATIVE_REUSE", "1");
            with_reuse.env("TESSERA_NATIVE_REUSE_STATS", "1");
            let with_reuse = invoke(&mut with_reuse, b"1 2 3 4 5 6");
            assert_eq!(with_reuse.status.code(), output.status.code());
            assert_eq!(with_reuse.stdout, output.stdout);
            let stats = String::from_utf8_lossy(&with_reuse.stderr);
            assert!(
                stats.contains("native-array-reuse refused=Unsupported"),
                "{stats}"
            );
            assert!(stats.contains("reuses=0"), "{stats}");
            let mut empty = Command::new(&executable);
            empty.args(["--dims", "m=2,n=0"]);
            let output = invoke(&mut empty, b"");
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, "⟨result: []⟩\n".as_bytes());
            let mut overflow = Command::new(&executable);
            overflow.args(["--dims", "m=1,n=1", "--json"]);
            let output = invoke(&mut overflow, b"9223372036854775807");
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(output.stdout.is_empty());
            let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(failure["class"], "arithmetic");
        }
    }
}

#[test]
fn materialized_view_is_retained_when_reuse_is_requested() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x) : Matrix Int m n → Vec Int _ ← ((x + x) → flatten) + (x → flatten)\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let launcher = distribution_launcher(dir.path());
    for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
        let mut command = Command::new(&executable);
        command.args(["--dims", "m=2,n=2"]);
        command.env("TESSERA_NATIVE_REUSE", "1");
        command.env("TESSERA_NATIVE_REUSE_STATS", "1");
        let output = invoke(&mut command, b"1 2 3 4");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, "⟨result: [3, 6, 9, 12]⟩\n".as_bytes());
        let stats = String::from_utf8_lossy(&output.stderr);
        assert!(
            stats.contains("native-array-reuse refused=Unsupported"),
            "{stats}"
        );
        assert!(stats.contains("allocations=2 reuses=0"), "{stats}");
    }
}

#[test]
fn fused_region_consumes_flattened_shape_and_keeps_reuse_disabled() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x) : Matrix Int m n → Vec Int _ ←\n  y ← x → flatten\n  (y + y) * y\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_launcher(true, false, |_, launcher, _| {
            let program = array_wire::Array::decode(&launcher.bytes).unwrap();
            assert!(!program.fusions.is_empty());
            assert!(matches!(
                reuse::plan(&program),
                Err(reuse::Refusal::FusionMetadata)
            ));
        })
        .unwrap();
    let launcher = distribution_launcher(dir.path());
    for fused in [false, true] {
        let root = dir.path().join(if fused { "fused" } else { "ordered" });
        fs::create_dir(&root).unwrap();
        for executable in application(&root, &launcher, &linked, helper.as_ref(), fused) {
            let mut command = Command::new(&executable);
            command.args(["--dims", "m=2,n=2"]);
            command.env("TESSERA_NATIVE_REUSE", "1");
            command.env("TESSERA_NATIVE_REUSE_STATS", "1");
            let output = invoke(&mut command, b"1 2 3 4");
            assert!(output.status.success(), "{output:?}");
            assert_eq!(output.stdout, "⟨result: [2, 8, 18, 32]⟩\n".as_bytes());
            let stats = String::from_utf8_lossy(&output.stderr);
            assert!(
                stats.contains(if fused {
                    "native-array-reuse refused=FusionMetadata"
                } else {
                    "native-array-reuse refused=Unsupported"
                }),
                "{stats}"
            );
            assert!(stats.contains("reuses=0"), "{stats}");
        }
    }
}

#[test]
fn unsupported_reverse_rule_is_refused_before_native_entry() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x,ids) : Matrix F32 v d × Vec F32 t → Matrix F32 v d ← grad(sum (embedding(x,ids)),x)\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let error = linked
        .with_native_launcher(false, false, |_, _, _| {
            panic!("reverse pass reached native entry")
        })
        .unwrap_err();
    assert_eq!(error.class, FailureClass::UnsupportedTarget);
    assert_eq!(error.operation.as_deref(), Some("embedding"));
    assert!(error.message.contains("reverse rule"), "{error}");
}

#[test]
fn decoder_rejects_a_tape_that_reads_an_unretained_slot() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x) : Vec Real n → Vec Real n ←\n  y ← x + 1\n  grad(sum (y * y),x)\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    for fuse in [false, true] {
        linked
            .with_native_launcher(fuse, false, |_, launcher, _| {
                let program = array_wire::Array::decode(&launcher.bytes).unwrap();
                let (index, stage) = program
                    .boundaries
                    .iter()
                    .enumerate()
                    .find_map(|(index, boundary)| {
                        let stage = boundary.stage.as_ref()?;
                        stage.layout.as_ref().map(|_| (index, stage))
                    })
                    .unwrap();
                // The product's pull reads `y`, so fusion must keep it.
                let [primal] = stage.operands[..] else {
                    panic!("{:?}", stage.operands)
                };
                assert!(primal > 0 && primal < index);
                assert!(program.fusions.is_empty());
                let word = |value: usize| (value as u32).to_le_bytes();
                let mut needle = vec![array_wire::Action::Layout as u8];
                for value in [stage.index, 1, primal] {
                    needle.extend(word(value));
                }
                let at = launcher
                    .bytes
                    .windows(needle.len())
                    .position(|bytes| bytes == needle)
                    .unwrap()
                    + needle.len()
                    - 4;
                let tampered = |slot: usize| {
                    let mut bytes = launcher.bytes.clone();
                    bytes[at..at + 4].copy_from_slice(&word(slot));
                    array_wire::Array::decode(&bytes).is_some()
                };
                assert!(tampered(primal));
                // The stage's own result and later slots do not exist yet.
                assert!(!tampered(index + 1));
                assert!(!tampered(usize::MAX));
                // Fusing the squares into their sum would hide `y * y`,
                // whose extents the reverse pass reads.
                let mut fused = launcher.bytes.clone();
                fused.extend_from_slice(array_wire::FUSION);
                for value in [1, primal, primal + 2, 0] {
                    fused.extend(word(value));
                }
                assert!(array_wire::Array::decode(&fused).is_none());
            })
            .unwrap();
    }
}

#[test]
fn emitted_square_reverse_accumulates_shared_target() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    for ty in ["F32", "Real"] {
        let root = dir.path().join(ty);
        fs::create_dir(&root).unwrap();
        let source = format!("main(x) : Vec {ty} n → Vec {ty} n ← grad(sum (x * x),x)\n");
        let entry = root.join("main.tes");
        fs::write(&entry, source).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let ordered_root = root.join("ordered");
        let fused_root = root.join("fused");
        fs::create_dir(&ordered_root).unwrap();
        fs::create_dir(&fused_root).unwrap();
        let ordered = application(&ordered_root, &launcher, &linked, helper.as_ref(), false);
        let fused = application(&fused_root, &launcher, &linked, helper.as_ref(), true);
        assert!(!ordered.is_empty());
        for (ordered, fused) in ordered.iter().zip(&fused) {
            let mut a = Command::new(ordered);
            let mut b = Command::new(fused);
            b.env("TESSERA_NATIVE_REUSE", "1");
            b.env("TESSERA_NATIVE_REUSE_STATS", "1");
            let a = invoke(&mut a, b"-0 1.5 -2");
            let b = invoke(&mut b, b"-0 1.5 -2");
            assert!(a.status.success(), "{a:?}");
            assert_eq!(a.stdout, "⟨result: [0, 3, -4]⟩\n".as_bytes());
            assert_eq!(a.stdout, b.stdout);
            let mut unfused_reuse = Command::new(ordered);
            unfused_reuse.env("TESSERA_NATIVE_REUSE", "1");
            unfused_reuse.env("TESSERA_NATIVE_REUSE_STATS", "1");
            let unfused_reuse = invoke(&mut unfused_reuse, b"-0 1.5 -2");
            assert!(unfused_reuse.status.success(), "{unfused_reuse:?}");
            assert_eq!(unfused_reuse.stdout, a.stdout);
            let unfused_stats = String::from_utf8_lossy(&unfused_reuse.stderr);
            assert!(
                unfused_stats.contains("native-array-reuse refused=Unsupported"),
                "{unfused_stats}"
            );
            assert!(unfused_stats.contains("reuses=0"), "{unfused_stats}");
            let stats = String::from_utf8_lossy(&b.stderr);
            assert!(stats.contains("native-array-reuse refused="), "{stats}");
            assert!(stats.contains("reuses=0"), "{stats}");
            let overflow_inputs: &[&[u8]] = if ty == "F32" {
                &[b"3.4e38", b"1.5e19 1.5e19"]
            } else {
                &[b"1.79e308", b"1.2e154 1.2e154"]
            };
            for &input in overflow_inputs {
                for json in [false, true] {
                    let mut a = Command::new(ordered);
                    let mut b = Command::new(fused);
                    b.env("TESSERA_NATIVE_REUSE", "1");
                    if json {
                        a.arg("--json");
                        b.arg("--json");
                    }
                    let a = invoke(&mut a, input);
                    let b = invoke(&mut b, input);
                    assert_eq!(a.status.code(), Some(1), "{a:?}");
                    assert_eq!(a.status.code(), b.status.code());
                    assert_eq!(a.stdout, b.stdout);
                    assert_eq!(a.stderr, b.stderr);
                }
            }
        }
    }
}

#[test]
fn emitted_square_reverse_through_retained_view() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x) : Matrix Real m n → Matrix Real m n ←\n  y ← x → flatten\n  grad(sum (y * y),x)\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let launcher = distribution_launcher(dir.path());
    for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
        let mut command = Command::new(&executable);
        command.args(["--dims", "m=2,n=2"]);
        command.env("TESSERA_NATIVE_REUSE", "1");
        command.env("TESSERA_NATIVE_REUSE_STATS", "1");
        let output = invoke(&mut command, b"1 -2 3 -4");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, "⟨result: [[2, -4], [6, -8]]⟩\n".as_bytes());
        let stats = String::from_utf8_lossy(&output.stderr);
        assert!(stats.contains("refused=Unsupported"), "{stats}");
        assert!(stats.contains("reuses=0"), "{stats}");
    }
}

#[test]
fn view_only_entry_returns_without_staging() {
    let helper = Helper::for_tests();
    if helper.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "main(x) : Matrix Int m n → Vec Int _ ← x → flatten\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let launcher = distribution_launcher(dir.path());
    for executable in application(dir.path(), &launcher, &linked, helper.as_ref(), false) {
        let mut command = Command::new(&executable);
        command.args(["--dims", "m=2,n=2"]);
        command.env("TESSERA_NATIVE_REUSE", "1");
        command.env("TESSERA_NATIVE_REUSE_STATS", "1");
        let output = invoke(&mut command, b"1 2 3 4");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, "⟨result: [1, 2, 3, 4]⟩\n".as_bytes());
        let stats = String::from_utf8_lossy(&output.stderr);
        assert!(stats.contains("refused=Unsupported"), "{stats}");
        assert!(stats.contains("allocations=0 reuses=0"), "{stats}");
    }
}
