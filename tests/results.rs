#[path = "support/builds.rs"]
mod builds;

use std::{
    io::Write,
    process::{Command, Output, Stdio},
};
use tessera::{
    ExecutionFailure, FailureClass,
    composite::Program,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, IoError, Project, ProviderError,
        VirtualProvider,
    },
    observe::{CapturePolicy, Classification, Grant::Metadata, coverage::ScalarCoverage},
};

#[test]
fn error_sets_keep_constructor_identity_and_require_exhaustive_handling() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/error-sets");
    let fixture = |name| Project::load(directory.join(name)).unwrap().link().unwrap();
    let linked = fixture("handled.tes");
    let plan = linked.scalar_plan().unwrap();
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut effects = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    for (input, result) in [("0", 7), ("1", 11), ("2", 22)] {
        assert_eq!(
            plan.run(input, false, &mut effects).unwrap().0,
            format!("⟨result: {result}⟩")
        );
    }
    let failure = plan.run("3", false, &mut effects).unwrap_err();
    assert_eq!(failure.class, FailureClass::Arithmetic);

    for (file, line, message) in [
        (
            "missing.tes",
            10,
            "missing Err(Failed(false) from WriteError@",
        ),
        ("narrow.tes", 6, "postfix ? cannot propagate WriteError@"),
    ] {
        let linked = fixture(file);
        let error = linked.scalar_plan().err().expect("invalid error set");
        assert!(error.contains(&format!("line {line}:")), "{error}");
        assert!(error.contains(message), "{error}");
    }
    let error =
        Program::parse("main : Result Int String → Result Int Never\nmain(input) ← Ok(input?)")
            .err()
            .expect("Never cannot admit a propagated error");
    assert!(
        error.contains("postfix ? cannot propagate String as Never"),
        "{error}"
    );
}

#[test]
fn error_sets_preserve_unknown_outcomes_without_catching_host_failures() {
    struct FailingReplace;

    impl EffectProvider for FailingReplace {
        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::ReplaceFileAtomic
        }

        fn replace_file_atomic(&mut self, _: &str, _: &[u8]) -> Result<(), ProviderError> {
            Err(IoError::CommitDurabilityUnknown.into())
        }
    }

    struct AbortingReplace(FailureClass);

    impl EffectProvider for AbortingReplace {
        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::ReplaceFileAtomic
        }

        fn replace_file_atomic(&mut self, _: &str, _: &[u8]) -> Result<(), ProviderError> {
            Err(ProviderError::Abort(ExecutionFailure::new(
                self.0, "replace", "stopped",
            )))
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("main.tes");
    std::fs::write(
        &path,
        "use std.fs (replaceFileAtomic)\n\
         type ReplaceError ← Replace(IOError)\n\
         type InputError ← InvalidInput()\n\
         main(valid: Bool) → Result Unit (ErrorSet (InputError, ReplaceError)) ←\n  \
           if valid then Ok((replaceFileAtomic(\"data\", encodeUtf8(\"text\")) → mapErr(Replace))?) else Err(InvalidInput)\n",
    )
    .unwrap();
    let linked = Project::load(path).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().write("data");
    let run = |provider: &mut dyn EffectProvider| {
        plan.run_entry(
            "true",
            false,
            &mut EffectBindings::new(provider, &grants, &grants, &grants),
        )
        .unwrap_err()
    };

    let unknown = run(&mut FailingReplace);
    assert_eq!(unknown.class, FailureClass::ReturnedError);
    assert_eq!(
        unknown.message,
        "entry returned Err(Replace(CommitDurabilityUnknown))"
    );
    assert!(
        unknown.related.iter().any(|span| span.line == 5),
        "{unknown:?}"
    );
    for class in [FailureClass::HostAbort, FailureClass::ResourceLimit] {
        let failure = run(&mut AbortingReplace(class));
        assert_eq!(failure.class, class);
        assert_eq!(failure.operation.as_deref(), Some("replace"));
    }
}

#[test]
fn parallel_sum_fails_only_if_the_result_does_not_fit() {
    for (argument, expression, number) in [
        ("Seq I64", "parSum(xs)", "I64"),
        ("Vec I64 _", "xs → parSum", "I64"),
        ("Seq I64", "parSum(xs)", "I64"),
        ("Vec I64 _", "xs → parSum", "I64"),
    ] {
        let source = format!("f : {argument} → {number}\nf(xs) ← {expression}");
        let plan = Program::parse(&source).unwrap();
        for inspect in [false, true] {
            let (total, _) = plan
                .run_scalars("[[9223372036854775807,1,-1]]", inspect)
                .unwrap();
            assert!(total.ends_with("⟨result: 9223372036854775807⟩"), "{total}");
            let failure = plan
                .run_scalars("[[9223372036854775807,1]]", inspect)
                .unwrap_err();
            assert_eq!(failure.class, FailureClass::Arithmetic);
            assert_eq!(failure.operation.as_deref(), Some("parSum"));
            assert!(failure.to_string().contains("sum overflow"), "{failure}");
        }
        assert_eq!(
            plan.run_scalars("[[2,-7,14,-2]]", false).unwrap().0,
            "⟨result: 7⟩"
        );
        assert_eq!(plan.run_scalars("[[]]", false).unwrap().0, "⟨result: 0⟩");
    }
    let error = Program::parse("f : Seq F64 → F64\nf(xs) ← parSum(xs)")
        .err()
        .expect("parSum must reject floating-point reassociation");
    assert!(error.contains("parSum expects an integer"), "{error}");
    let empty = Program::parse("f : () → Int\nf() ← parSum([])").unwrap();
    assert_eq!(empty.run_scalars("", false).unwrap().0, "⟨result: 0⟩");
    let nested =
        Program::parse("f : Seq (Seq I64) → Seq I64\nf(xs) ← xs → parMap(parSum)").unwrap();
    assert_eq!(
        nested.run_scalars("[[[1,2],[3],[]]]", false).unwrap().0,
        "⟨result: [3, 3, 0]⟩"
    );
}

#[test]
fn parallel_primitives_run_and_explain_through_the_cli() {
    let fixture = "tests/fixtures/parallel.tes";
    let plan = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["plan", fixture])
        .output()
        .unwrap();
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let explanation = String::from_utf8(plan.stdout).unwrap();
    assert!(
        explanation.contains("CPU workers, ordered outcomes"),
        "{explanation}"
    );
    assert!(explanation.contains("checked prefixes"), "{explanation}");

    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["run", fixture, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"[[10,-6,4]]")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8(result.stdout).unwrap().trim(),
        "⟨result: 8⟩"
    );
}

#[test]
fn json_entry_exports_products_and_checks_returned_errors() {
    let plan = Program::parse(
        "main : Result (Seq Int) String → Result ⟨alphabet: String ∥ ids: Seq Int⟩ String\n\
         main(input) ←\n  ids ← input?\n  Ok(⟨alphabet: \"aλ\" ∥ ids: ids⟩)",
    )
    .unwrap();
    let (value, warnings) = plan.run_scalar_json_entry(r#"[{"ok":[0,1,1]}]"#).unwrap();
    assert_eq!(value, serde_json::json!({"alphabet":"aλ", "ids":[0,1,1]}));
    assert!(warnings.is_empty());
    let failure = plan
        .run_scalar_json_entry(r#"[{"err":"missing"}]"#)
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::ReturnedError);
    assert!(failure.to_string().contains("missing"));
    let not_result = Program::parse("main : String → String\nmain(text) ← text").unwrap();
    assert!(not_result.run_scalar_json_entry(r#"["a"]"#).is_err());
}

#[test]
fn options_and_results_are_first_class() {
    let plan = Program::parse(
        "f : Option Int × Result Int String → ⟨present: Option Int ∥ value: Int ∥ passed: Result Int String⟩\n\
         f(opt, result) ← ⟨present: if isOk(result) then Some(3) else None ∥ value: getOr(opt, 9) ∥ passed: result⟩",
    ).unwrap();
    for (raw, expected) in [
        (
            r#"[{"some":5},{"ok":7}]"#,
            "⟨present: Some(3), value: 5, passed: Ok(7)⟩",
        ),
        (
            r#"[null,{"err":"missing"}]"#,
            "⟨present: None, value: 9, passed: Err(\"missing\")⟩",
        ),
    ] {
        assert_eq!(plan.run_scalars(raw, false).unwrap().0, expected);
    }
    let plan = Program::parse("f : Int → Int\nf(i) ← Some(i) → getOr(quotient(1, i))").unwrap();
    assert_eq!(
        plan.run_scalars("0", false).unwrap_err().class,
        FailureClass::Arithmetic
    );
}

#[test]
fn propagation_is_scoped_and_keeps_checked_failure_separate() {
    let plan = Program::parse(
        "f : Result Int String → Result Bool String\n\
         work(r) ←\n  x ← r?\n  Ok(quotient(10, x))\n\
         f(r) ← Ok(isOk(work(r)))",
    )
    .unwrap();
    assert_eq!(
        plan.run_scalars(r#"[{"err":"stop"}]"#, false).unwrap().0,
        "⟨result: Ok(false)⟩"
    );
    assert_eq!(
        plan.run_scalars(r#"[{"ok":0}]"#, false).unwrap_err().class,
        FailureClass::Arithmetic
    );

    let lazy = Program::parse(
        "f : Result Int String → Result Int String\nf(r) ← if false then Ok(r?) else Ok(1)",
    )
    .unwrap();
    assert_eq!(
        lazy.run_scalars(r#"[{"err":"skip"}]"#, true)
            .unwrap()
            .0
            .lines()
            .last()
            .unwrap(),
        "⟨result: Ok(1)⟩"
    );
    for (source, diagnostic) in [
        (
            "f : Option Int → Result Int String\nf(opt) ← Ok(opt?)",
            "handle Option explicitly",
        ),
        (
            "f : Result Int String → Result Int Bool\nf(r) ← Ok(r?)",
            "convert it with mapErr",
        ),
        (
            "f : Result Int String → Int\nf(r) ← r?",
            "needs an enclosing Result return",
        ),
        (
            "f : Result Int String → Result Int String\nhelper(r) ← r?\nf(r) ← Ok(helper(r))",
            "needs an enclosing Result return",
        ),
    ] {
        let error = Program::parse(source).err().expect("expected diagnostic");
        assert!(error.contains(diagnostic), "{error}");
    }
}

#[test]
fn lexical_lambda_and_caller_propagate_to_their_own_boundaries() {
    let plan = Program::parse(
        "f : Result Int String × Result Int String → Result (Bool, Int) String
make(r) ← () ↦ Ok(quotient(10, r?))
f(inner, outer) ←
  work ← make(inner)
  done ← work()
  value ← outer?
  Ok((isOk(done), value))",
    )
    .unwrap();
    for (raw, expected) in [
        (r#"[{"err":"inner"},{"ok":7}]"#, "⟨result: Ok((false, 7))⟩"),
        (r#"[{"ok":2},{"ok":7}]"#, "⟨result: Ok((true, 7))⟩"),
        (
            r#"[{"err":"inner"},{"err":"outer"}]"#,
            "⟨result: Err(\"outer\")⟩",
        ),
    ] {
        assert_eq!(plan.run_scalars(raw, false).unwrap().0, expected);
    }
    let failure = plan
        .run_scalars(r#"[{"ok":0},{"err":"outer"}]"#, false)
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::Arithmetic);
    assert_eq!(failure.declaration.unwrap().line, 2);
    assert_eq!(failure.call.unwrap().line, 5);

    let plan = Program::parse(
        "f : Result Int String × Result Int String → Result Int String
f(first, second) ←
  value ← first?
  identity ← x ↦ x
  Ok(identity(value) + second?)",
    )
    .unwrap();
    assert_eq!(
        plan.run_scalars(r#"[{"err":"first"},{"err":"second"}]"#, false)
            .unwrap()
            .0,
        "⟨result: Err(\"first\")⟩"
    );
}

#[test]
fn a_captured_lambda_is_an_ordinary_result_callback() {
    let plan = Program::parse(
        "f : Result Int String × Result Int String → Result Int (Result Int String)
f(value, captured) ←
  mapper ← e ↦ Ok(captured?)
  value → mapErr(mapper)",
    )
    .unwrap();
    for (raw, expected) in [
        (r#"[{"ok":4},{"err":"unused"}]"#, "⟨result: Ok(4)⟩"),
        (
            r#"[{"err":"source"},{"err":"captured"}]"#,
            "⟨result: Err(Err(\"captured\"))⟩",
        ),
        (r#"[{"err":"source"},{"ok":3}]"#, "⟨result: Err(Ok(3))⟩"),
    ] {
        assert_eq!(plan.run_scalars(raw, false).unwrap().0, expected);
    }
}

#[test]
fn map_err_runs_only_on_error_and_lambdas_own_their_returns() {
    let plan = Program::parse(
        "f : Result Int Int × Result Int String → Result Int (Result Int String)\n\
         f(value, captured) ← value → mapErr(e ↦ Ok(quotient(10, e) + captured?))",
    )
    .unwrap();
    for (raw, expected) in [
        (r#"[{"ok":4},{"err":"unused"}]"#, "⟨result: Ok(4)⟩"),
        (
            r#"[{"err":2},{"err":"stop"}]"#,
            "⟨result: Err(Err(\"stop\"))⟩",
        ),
        (r#"[{"err":2},{"ok":3}]"#, "⟨result: Err(Ok(8))⟩"),
    ] {
        assert_eq!(plan.run_scalars(raw, false).unwrap().0, expected);
    }
    assert_eq!(
        plan.run_scalars(r#"[{"err":0},{"ok":3}]"#, false)
            .unwrap_err()
            .class,
        FailureClass::Arithmetic
    );
}

#[test]
fn result_callbacks_accept_partial_applications_and_keep_caller_propagation() {
    let plan = Program::parse(
        "f : Result Int Int × Result Int Int → Result Int Int\n\
         convert(base, error) ← base - error\n\
         f(value, captured) ←\n  \
           mapper ← convert(captured?)\n  \
           value → mapErr(mapper)",
    )
    .unwrap();
    for (raw, expected) in [
        (r#"[{"err":2},{"ok":10}]"#, "⟨result: Err(8)⟩"),
        (r#"[{"ok":4},{"err":11}]"#, "⟨result: Err(11)⟩"),
    ] {
        assert_eq!(plan.run_scalars(raw, false).unwrap().0, expected);
    }
    let plan = Program::parse(
        "f : Int → Result Int Int\n\
         apply(g, x) ← x → g\n\
         f(x) ← apply(Ok, x)",
    )
    .unwrap();
    assert_eq!(plan.run_scalars("4", false).unwrap().0, "⟨result: Ok(4)⟩");
}

#[test]
fn try_fold_keeps_order_and_stops_on_its_first_error() {
    let plan = Program::parse(
        "f : Seq Int → ⟨success: Bool ∥ folded: Result Int String⟩\n\
         validate(x) ← if x = 0 then Err(\"zero\") else Ok(x)\n\
         f(xs) ←\n  folded ← xs → tryFold((s,x) ↦ Ok(quotient(s, validate(x)?)), 100)\n  ⟨success: isOk(folded) ∥ folded: folded⟩",
    ).unwrap();
    for (raw, expected) in [
        ("[[2,5]]", "⟨success: true, folded: Ok(10)⟩"),
        ("[[]]", "⟨success: true, folded: Ok(100)⟩"),
        ("[[2,0,1]]", "⟨success: false, folded: Err(\"zero\")⟩"),
    ] {
        assert_eq!(plan.run_scalars(raw, false).unwrap().0, expected);
    }
    let named = Program::parse(
        "f : Seq Int → Result Int String\n\
         step(s,x) ← if x < 0 then Err(\"negative\") else Ok(s + quotient(10, x))\n\
         f(xs) ← tryFold(step, 0, xs)",
    )
    .unwrap();
    assert_eq!(
        named.run_scalars("[[-1,0]]", false).unwrap().0,
        "⟨result: Err(\"negative\")⟩"
    );
    assert_eq!(
        named.run_scalars("[[0,-1]]", false).unwrap_err().class,
        FailureClass::Arithmetic
    );
    assert!(
        Program::parse(
            "f : Seq Int → Result Int String\nf(xs) ← xs → tryFold((s,x) ↦ Ok(\"invalid\"), 0)"
        )
        .err()
        .unwrap()
        .contains("preserve state type")
    );
    let dense = Program::parse(
        "f : Vec Int _ → Result Int Int\n\
         f(xs) ← xs → tryFold((s,x) ↦ if x < 0 then Err(x) else Ok(s + x), 0)",
    )
    .unwrap();
    assert_eq!(
        dense.run_scalars("[[3,4]]", false).unwrap().0,
        "⟨result: Ok(7)⟩"
    );
}

#[test]
fn dropping_a_result_warns_and_explicit_discard_is_typed() {
    let plan = Program::parse(
        "f : Int → Int\n\
         f(x) ←\n  unused ← Ok(x)\n  _ ← Err(x)\n  _ ← discard(Err(x))\n  x",
    )
    .unwrap();
    let (_, warnings) = plan.run_scalars("3", false).unwrap();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings[0].contains("unused Result in 'unused'"),
        "{warnings:?}"
    );
    assert!(warnings[1].contains("unused Result in '_'"), "{warnings:?}");
    assert!(
        Program::parse("f : Int → Unit\nf(x) ← discard(x)")
            .err()
            .unwrap()
            .contains("discard does not accept Int")
    );
}

#[test]
fn cli_reports_returned_err_and_keeps_holes_distinct() {
    let run = |command, input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args([
                command,
                "tests/fixtures/result-boundaries.tes",
                "-",
                "--json",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let good = run("run", "[[206,187]]");
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    assert!(String::from_utf8_lossy(&good.stdout).contains("Ok(1)"));
    let bad = run("run", "[[255]]");
    assert!(!bad.status.success());
    let error: serde_json::Value = serde_json::from_slice(&bad.stderr).unwrap();
    assert_eq!(error["class"], "returned_error", "{error}");
    assert_eq!(
        error["message"],
        "entry returned Err(Decode(Utf8Error(byteOffset: 0)))"
    );
    assert!(run("inspect", "[[255]]").status.success());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hole.tes");
    std::fs::write(&path, "main(x: Int) → Result Int String ← ?\n").unwrap();
    let hole = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(path)
        .arg("--json")
        .output()
        .unwrap();
    let error: serde_json::Value = serde_json::from_slice(&hole.stderr).unwrap();
    assert_eq!(error["class"], "missing_implementation", "{error}");
}

#[test]
fn named_checked_recovery_preserves_the_boundary_between_err_and_failure() {
    let recovered = Program::parse(
        "f : I64 × I64 → I64\n\
         f(n, d) ← match quotientResult(n, d)\n  Ok(value) → value\n  Err(_) → 99",
    )
    .unwrap();
    for (input, expected) in [
        ("12 3", "4"),
        ("12 0", "99"),
        ("-9223372036854775808 -1", "99"),
    ] {
        assert_eq!(
            recovered.run_scalars(input, false).unwrap().0,
            format!("⟨result: {expected}⟩")
        );
    }
    let modeled =
        Program::parse("f : I64 × I64 → Result I64 String\nf(n, d) ← quotientResult(n, d)")
            .unwrap();
    for (input, expected) in [
        ("12 0", "Err(\"DivisionByZero\")"),
        ("-9223372036854775808 -1", "Err(\"Overflow\")"),
    ] {
        assert_eq!(
            modeled.run_scalars(input, false).unwrap().0,
            format!("⟨result: {expected}⟩")
        );
    }
    let checked =
        Program::parse("f : I64 → Result I64 String\nf(d) ← quotientResult(quotient(12, d), 1)")
            .unwrap();
    let error = checked.run_scalars("0", false).unwrap_err();
    assert_eq!(error.class, FailureClass::Arithmetic);
    assert_eq!(error.operation.as_deref(), Some("quotient"));
}

fn run_result_fixture(path: &str, input: &[u8], stdout: bool) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["run", path, "-", "--json"])
        .args(stdout.then_some("--stdout"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn main_exit_reports_the_result_without_rolling_back_prior_effects() {
    let path = "tests/fixtures/main-result.tes";
    let good = run_result_fixture(path, b"3", true);
    assert!(good.status.success(), "{good:?}");
    assert_eq!(good.stdout, "before\nafter\n⟨result: Ok(4)⟩\n".as_bytes());

    let bad = run_result_fixture(path, b"0", true);
    assert_eq!(bad.status.code(), Some(1), "{bad:?}");
    assert_eq!(bad.stdout, b"before\n");
    let error: serde_json::Value = serde_json::from_slice(&bad.stderr).unwrap();
    assert_eq!(error["class"], "returned_error", "{error}");
    assert_eq!(error["operation"], "result", "{error}");
    assert_eq!(error["message"], "entry returned Err(\"DivisionByZero\")");
}

#[test]
fn launcher_checks_ensures_against_the_actual_result_variant() {
    let path = "tests/fixtures/result-contracts.tes";
    let good = run_result_fixture(path, b"6", true);
    assert!(good.status.success(), "{good:?}");
    assert_eq!(good.stdout, "before\n⟨result: Ok(2)⟩\n".as_bytes());

    for (input, class, declaration) in [
        (b"-1".as_slice(), "precondition", 10),
        (b"0".as_slice(), "returned_error", 8),
        (b"1".as_slice(), "postcondition", 11),
        (b"4".as_slice(), "predicate_evaluation", 12),
        (b"5".as_slice(), "postcondition", 11),
    ] {
        let out = run_result_fixture(path, input, true);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["class"], class, "{error}");
        assert_eq!(error["declaration"]["line"], declaration, "{error}");
        assert_eq!(
            out.stdout,
            if input == b"-1" {
                b"".as_slice()
            } else {
                b"before\n"
            }
        );
    }
}

#[test]
fn a_helper_checks_its_propagated_err_before_returning_to_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(
        &path,
        "checked(n: Int) → Result Int String\n  \
         spec\n    ensures isOk(result)\n  \
         ←\n    value ← quotientResult(12, n)?\n    Ok(value)\n\
         main(n: Int) → Int ←\n  \
           match checked(n)\n    Ok(value) → value\n    Err(_) → 99\n",
    )
    .unwrap();
    let path = path.to_str().unwrap();
    let success = run_result_fixture(path, b"3", false);
    assert!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    let failure = run_result_fixture(path, b"0", false);
    assert_eq!(failure.status.code(), Some(1));
    let failure: serde_json::Value = serde_json::from_slice(&failure.stderr).unwrap();
    assert_eq!(failure["class"], "postcondition", "{failure}");
    assert_eq!(failure["declaration"]["line"], 3, "{failure}");
    assert_eq!(failure["call"]["line"], 8, "{failure}");
}

#[test]
fn result_contracts_check_ranked_helper_outputs_on_both_cpu_paths() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(
        &path,
        r#"dot(x: Vec I64 n,y: Vec I64 n) → I64 ← sum(x × y)
main(x: Seq I64,y: Seq I64) → Result I64 String
  spec
    ensures isOk(result) ∧ dot(stack(x), stack(x)) ≥ 0
  ← quotientResult(dot(stack(x), stack(y)), 1)
"#,
    )
    .unwrap();
    let linked = Project::load(path.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap();
    let program = linked.composite_program().unwrap();
    assert_eq!(
        program.run_scalar_entry("[[1,2],[3,4]]").unwrap().0,
        "⟨result: Ok(11)⟩"
    );
    let failure = program.run_scalar_entry("[[1,2],[3]]").unwrap_err();
    assert_eq!(failure.class, FailureClass::Precondition);
    assert_eq!(failure.operation.as_deref(), Some("array_call_shape"));

    for backend in builds::backends() {
        let binary = dir.path().join(backend);
        let build = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build", "--backend", backend, "--json"])
            .arg(&path)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        let native = |input: &[u8]| {
            let mut child = Command::new(&binary)
                .arg("--json")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input).unwrap();
            child.wait_with_output().unwrap()
        };
        let success = native(b"[[1,2],[3,4]]");
        assert!(success.status.success(), "{success:?}");
        assert_eq!(success.stdout, "⟨result: Ok(11)⟩\n".as_bytes());
        let rejected = native(b"[[1,2],[3]]");
        assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
        assert!(rejected.stdout.is_empty());
        let failure: serde_json::Value = serde_json::from_slice(&rejected.stderr).unwrap();
        assert_eq!(failure["class"], "precondition");
        assert_eq!(failure["operation"], "array_call_shape");

        let input = "[[9223372036854775807],[0]]";
        let reference = linked.execution_failure(program.run_scalar_entry(input).unwrap_err());
        assert_eq!(reference.class, FailureClass::PredicateEvaluation);
        let rejected = native(input.as_bytes());
        assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
        let failure: serde_json::Value = serde_json::from_slice(&rejected.stderr).unwrap();
        assert_eq!(failure, serde_json::to_value(reference).unwrap());
    }
}

#[test]
fn scalar_coverage_counts_the_variants_that_reach_each_ensures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(
        &path,
        "main(n: Int) → Result Int String\n  \
         spec\n    ensures if isOk(result) then n > 0 else true\n  \
         ←\n    _ ← quotient(10, n)\n    quotientResult(12, n - 1)",
    )
    .unwrap();
    let program = Project::load(path.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap()
        .composite_program()
        .unwrap();
    let grant = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let mut coverage = ScalarCoverage::new(&program, grant, Classification::Public).unwrap();
    let coverage_counts = |report: tessera::observe::coverage::ScalarReport<'_>| {
        let counts = report
            .expression_sites
            .iter()
            .find_map(|site| site.returned_variants.as_ref())
            .unwrap();
        (counts.ok.value, counts.err.value)
    };
    assert_eq!(coverage_counts(coverage.report()), (0, 0));
    assert_eq!(
        coverage.run("0").unwrap_err().class,
        FailureClass::Arithmetic
    );
    assert_eq!(coverage_counts(coverage.report()), (0, 0));
    coverage.run("1").unwrap();
    assert_eq!(coverage_counts(coverage.report()), (0, 1));
    coverage.run("2").unwrap();
    assert_eq!(coverage_counts(coverage.report()), (1, 1));
    assert_eq!(
        coverage.run("-1").unwrap_err().class,
        FailureClass::Postcondition
    );
    assert_eq!(coverage_counts(coverage.report()), (2, 1));
}

#[test]
fn ordered_provider_path_preserves_effects_before_propagation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("effects.tes");
    std::fs::write(
        &path,
        "use std.io (printOrFail as print)\n\
         main(bytes: Bytes) → Result String Utf8Error ←\n  \
           _ ← print(\"before\")\n  \
           text ← bytes → decodeUtf8?\n  \
           _ ← print(\"after\")\n  \
           Ok(text)\n",
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(path)
        .args(["-", "--stdout", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"[[255]]").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "before\n");
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["class"], "returned_error", "{error}");
}

#[test]
fn scalar_coverage_records_a_contract_on_a_plain_number() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(
        &path,
        "main(n: Int) → Int\n  spec\n    ensures result = n\n  ← n",
    )
    .unwrap();
    let program = Project::load(path.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap()
        .composite_program()
        .unwrap();
    let grant = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let mut coverage = ScalarCoverage::new(&program, grant, Classification::Public).unwrap();
    coverage.run("5").unwrap();
    // Ok and Err counts apply only to a function that returns a Result.
    let report = coverage.report();
    assert!(
        report
            .expression_sites
            .iter()
            .all(|site| site.returned_variants.is_none())
    );
}
