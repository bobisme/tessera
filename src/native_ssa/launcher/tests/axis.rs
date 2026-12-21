use super::*;

#[test]
fn ordered_axis_reductions_match_interpreter_on_packaged_emitters() {
    let clang = Clang::discover().ok();
    if clang.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    let max = i64::MAX;
    let cases: &[(&str, &str, &[i64], &str)] = &[
        (
            "main(x) : Matrix Int m n → Vec Int n ← x → sumAxis 0\n",
            "m=3,n=2",
            &[max, max, 0, 1, 1, 0],
            "logical index 4",
        ),
        (
            "main(x) : Matrix Int m n → Vec Int m ← x → sumAxis 1\n",
            "m=2,n=3",
            &[max, 0, 1, max, 1, 0],
            "logical index 2",
        ),
        (
            "main(x) : Matrix Int m n → Vec Int n ← x → sumAxis 0\n",
            "m=3,n=2",
            &[1, 2, 3, 4, 5, 6],
            "",
        ),
        (
            "main(x) : Matrix Int m n → Vec Int n ← x → sumAxis 0\n",
            "m=0,n=2",
            &[],
            "",
        ),
        (
            "main(x) : Matrix Int m n → Vec Int m ← x → sumAxis 1\n",
            "m=2,n=0",
            &[],
            "",
        ),
        (
            "main(x) : Matrix Int m n → Vec Int n ← x → transpose → sumAxis 1\n",
            "m=2,n=3",
            &[1, 2, 3, 4, 5, 6],
            "",
        ),
        (
            "main(x) : Array Int [a,b,c] → Matrix Int a c ← x → sumAxis 1\n",
            "a=2,b=2,c=2",
            &[1, 2, 3, 4, 5, 6, 7, 8],
            "",
        ),
        (
            "main(x) : Matrix Int m n → Vec Int n ← x → transpose → sumAxis 1\n",
            "m=2,n=2",
            &[max, 0, 1, 0],
            "logical index 1",
        ),
    ];
    for (i, (source, dims, input, failure_text)) in cases.iter().enumerate() {
        let root = dir.path().join(format!("case-{i}"));
        fs::create_dir(&root).unwrap();
        let path = root.join("main.tes");
        fs::write(&path, source).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let expected = linked
            .composite_program()
            .unwrap()
            .run_dims_with_failure(input, dims, false)
            .map_err(|failure| linked.execution_failure(failure));
        if !failure_text.is_empty() {
            assert!(
                expected
                    .as_ref()
                    .unwrap_err()
                    .to_string()
                    .contains(failure_text)
            );
        }
        let text = input
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        for exe in application(&root, &launcher, &linked, clang.as_ref(), false) {
            let output = invoke(
                Command::new(exe).args(["--json", "--dims", dims]),
                text.as_bytes(),
            );
            match &expected {
                Ok(value) => {
                    assert!(output.status.success(), "{output:?}");
                    assert_eq!(output.stdout, format!("{value}\n").as_bytes());
                }
                Err(failure) => {
                    assert_eq!(output.status.code(), Some(1), "{output:?}");
                    assert!(output.stdout.is_empty());
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap(),
                        serde_json::json!(failure)
                    );
                }
            }
        }
    }
}

#[test]
fn floating_axis_sum_matches_reference_and_failure() {
    let clang = Clang::discover().ok();
    if clang.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    for ty in ["F32", "Real"] {
        let root = dir.path().join(ty);
        fs::create_dir(&root).unwrap();
        let path = root.join("main.tes");
        fs::write(
            &path,
            format!("main(x) : Matrix {ty} m n → Vec {ty} n ← x → sumAxis 0\n"),
        )
        .unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let program = linked.composite_program().unwrap();
        let executables = application(&root, &launcher, &linked, clang.as_ref(), false);
        for input in ["1 -0 3.5 4", "3.4e38 1 3.4e38 2"] {
            let values = input
                .split_whitespace()
                .map(|x| x.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            let expected = if ty == "F32" {
                program.run_f32_with_failure(
                    &values.iter().map(|x| *x as f32).collect::<Vec<_>>(),
                    "m=2,n=2",
                    false,
                )
            } else {
                program.run_real_with_failure(&values, "m=2,n=2", false)
            }
            .map_err(|failure| linked.execution_failure(failure));
            for exe in &executables {
                let output = invoke(
                    Command::new(exe).args(["--json", "--dims", "m=2,n=2"]),
                    input.as_bytes(),
                );
                match &expected {
                    Ok(value) => {
                        assert!(output.status.success(), "{output:?}");
                        assert_eq!(output.stdout, format!("{value}\n").as_bytes());
                    }
                    Err(failure) => {
                        assert_eq!(output.status.code(), Some(1), "{output:?}");
                        assert_eq!(
                            serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap(),
                            serde_json::json!(failure)
                        );
                    }
                }
            }
        }
    }
}
