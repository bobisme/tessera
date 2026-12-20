use std::{fs, process::Command};
use tessera::{
    FailureClass,
    composite::{ArrayRecord, InputGroup, NativePlan, Program, TensorLeaf},
    observe::{
        CapturePolicy, Classification, Grant, Mode,
        arrays::{
            ArrayFallback, ArrayGuard, ArrayInput, ArrayPath, ArrayPrecision, ArrayRecorder,
            ArraySite,
        },
    },
};

#[test]
fn specialized_closures_capture_logical_strided_and_compacted_values() {
    let source =
        "f : Matrix Int 3 4 → ⟨strided: Vec Int 4 ∥ compacted: Vec Int 4 ∥ offset: Vec Int 4⟩
pack(view) ← () ↦ ⟨flat: view → flatten ∥ copied: view → compact → flatten⟩
f(x) ←
  first ← x → sliceAxis 0 0 2 → sliceAxis 1 1 3 → transpose
  offset ← x → sliceAxis 0 1 3 → sliceAxis 1 1 3 → transpose
  a ← pack(first)
  b ← pack(first → compact)
  c ← pack(offset)
  ⟨strided: a().flat ∥ compacted: b().copied ∥ offset: c().flat⟩";
    let plan = Program::parse(source).unwrap();
    let input = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    let expected = "⟨strided: [1, 5, 2, 6], compacted: [1, 5, 2, 6], offset: [5, 9, 6, 10]⟩";
    assert_eq!(plan.run_dims(&input, "").unwrap(), expected);
    assert_eq!(plan.reference_dims(&input, "").unwrap(), expected);

    for mode in [NativePlan::Auto, NativePlan::Materialized] {
        let rust = plan.rust_array_observed(mode).unwrap();
        assert_eq!(
            rust.matches("fn helper_").count(),
            usize::from(mode == NativePlan::Auto)
        );
        compile_generated(
            &rust,
            &format!(
                r#"
                let mut recorder = ArrayRecorder::for_public_metadata(32).unwrap();
                assert_eq!(kernel_dims_observed(&{input:?}, "", &mut recorder).unwrap(), {expected:?});
                let copies = recorder.records().iter().filter(|r| r.path == ArrayPath::Materialized).count();
                assert!(copies >= 4, "{{copies}}");
                "#
            ),
        );
    }
}

const MATMUL: &str = include_str!("../examples/matmul.tes");
const ATTENTION: &str = include_str!("../examples/attention.tes");
const GUARD: &str = "f : Matrix F32 m 2 → Matrix F32 m 2
fixed : Matrix F32 3 2 → Matrix F32 3 2
fixed(x) ← x
f(x) ← fixed(x)";
const REUSED: &str = include_str!("fixtures/array-helpers/shared-view.tes");

fn recorder(capacity: usize) -> ArrayRecorder {
    let grant = Grant::Metadata;
    ArrayRecorder::new(
        CapturePolicy::new(grant, grant, grant, grant),
        Classification::Public,
        capacity,
    )
    .unwrap()
}

#[test]
fn records_actual_product_fallback_and_empty_work() {
    let plan = Program::parse(MATMUL).unwrap();
    let mut recorder = recorder(8);
    let dims = "m=1,k=1,n=1";
    let cases = [
        (
            [3, 5],
            dims,
            ArrayPath::ColumnProduct,
            Some(ArrayFallback::Layout),
        ),
        (
            [i64::MAX, 2],
            dims,
            ArrayPath::CheckedProduct,
            Some(ArrayFallback::ArithmeticBound),
        ),
    ];
    for (inputs, dims, path, fallback) in cases {
        let result = plan.run_array_observed(
            ArrayInput::Int(&inputs),
            dims,
            Mode::Optimized,
            &mut recorder,
        );
        assert_eq!(
            result.map_err(|failure| failure.to_string()),
            plan.run_dims(&inputs, dims)
        );
        let product = recorder.records().last().unwrap();
        assert_eq!(product.path, path);
        assert_eq!(product.fallback, fallback);
        assert_eq!(product.precision, ArrayPrecision::Int64);
        assert_eq!(product.succeeded, inputs[0] == 3);
        assert_eq!(
            product.failure_class,
            (!product.succeeded).then_some(FailureClass::Arithmetic)
        );
    }
    assert_eq!(
        plan.run_array_observed(
            ArrayInput::Int(&[]),
            "m=2,k=0,n=2",
            Mode::Optimized,
            &mut recorder
        )
        .unwrap(),
        plan.run_dims(&[], "m=2,k=0,n=2").unwrap(),
    );
    assert_eq!(recorder.records().last().unwrap().path, ArrayPath::Empty);

    let tiled = [2; 4 + 16];
    assert_eq!(
        plan.run_array_observed(
            ArrayInput::Int(&tiled),
            "m=4,k=1,n=16",
            Mode::Optimized,
            &mut recorder,
        )
        .map_err(|failure| failure.to_string()),
        plan.run_dims(&tiled, "m=4,k=1,n=16"),
    );
    #[cfg(target_arch = "x86_64")]
    let has_avx512 = std::arch::is_x86_feature_detected!("avx512f");
    #[cfg(not(target_arch = "x86_64"))]
    let has_avx512 = false;
    let tiled_path = if has_avx512 {
        (ArrayPath::Avx512Product, None)
    } else {
        (
            ArrayPath::DenseProduct,
            Some(ArrayFallback::SimdRequirements),
        )
    };
    let product = recorder.records().last().unwrap();
    assert_eq!((product.path, product.fallback), tiled_path);
}

#[test]
fn records_first_failed_guard_including_terminal_boundary() {
    let plan = Program::parse(GUARD).unwrap();
    let grouped = plan
        .group_inputs(&InputGroup::Record(vec![(
            "weight".into(),
            InputGroup::Input("x".into()),
        )]))
        .unwrap();
    let mut recorder = recorder(8);
    for input in [&[1., 2.][..], &[1., 2., 3., 4., 5., 6.]] {
        let expected = plan.run_f32_with_failure(input, "", false);
        let result =
            plan.run_array_observed(ArrayInput::F32(input), "", Mode::Optimized, &mut recorder);
        assert_eq!(result, expected);
        let value = ArrayRecord::Record(vec![(
            "weight".into(),
            ArrayRecord::Tensor(TensorLeaf {
                shape: vec![input.len() / 2, 2],
                values: input.to_vec(),
            }),
        )]);
        assert_eq!(grouped.run_f32(&value), expected);
        let guard = recorder.records().last().unwrap();
        assert!(matches!(guard.site, ArraySite::Guard(_, _)));
        assert_eq!(guard.succeeded, result.is_ok());
        assert_eq!(
            guard.failure_class,
            result.as_ref().err().map(|error| error.class)
        );
        assert_eq!(guard.precision, ArrayPrecision::Float32);
        assert!(
            !recorder
                .records()
                .iter()
                .any(|event| matches!(event.site, ArraySite::Step(_)))
        );
    }
}

#[test]
fn records_one_fused_attention_duration_and_reference_selection() {
    let plan = Program::parse(ATTENTION).unwrap();
    let mut recorder = recorder(8);
    let input = [1., 2., 3.];
    let dims = "b=1,h=1,q=1,k=1,d=1,v=1";
    for (mode, path, fallback) in [
        (Mode::Optimized, ArrayPath::FusedAttention, None),
        (
            Mode::Reference,
            ArrayPath::SeparateAttention,
            Some(ArrayFallback::Reference),
        ),
    ] {
        let result = plan.run_array_observed(ArrayInput::F64(&input), dims, mode, &mut recorder);
        assert_eq!(result.unwrap(), "⟨result: [[[[3]]]]⟩");
        let steps: Vec<_> = recorder
            .records()
            .iter()
            .filter(|event| matches!(event.site, ArraySite::Step(_)))
            .collect();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].path, path);
        assert_eq!(steps[0].fallback, fallback);
        assert_eq!(steps[0].precision, ArrayPrecision::Float64);
    }
    let failure = plan
        .run_array_observed(
            ArrayInput::F64(&[3.]),
            "b=1,h=1,q=1,k=1,d=0,v=1",
            Mode::Optimized,
            &mut recorder,
        )
        .unwrap_err();
    assert!(failure.to_string().contains("nonempty depth and keys"));
    let rejected = recorder.records().last().unwrap();
    assert_eq!(
        rejected.path,
        ArrayPath::GuardRejected(ArrayGuard::NonemptyAttentionDepthAndKeys)
    );
    assert!(!rejected.succeeded);
    assert_eq!(rejected.failure_class, Some(failure.class));

    for (input, dims, path) in [
        (&[2., 3.][..], "b=1,h=1,q=0,k=1,d=1,v=1", ArrayPath::Empty),
        (
            &[2., 3.][..],
            "b=1,h=1,q=1,k=1,d=1,v=0",
            ArrayPath::FusedAttention,
        ),
    ] {
        assert_eq!(
            plan.run_array_observed(ArrayInput::F64(input), dims, Mode::Optimized, &mut recorder)
                .map_err(|failure| failure.to_string()),
            plan.run_real(input, dims),
        );
        assert_eq!(recorder.records().last().unwrap().path, path);
    }

    let mut limited = self::recorder(1);
    assert!(
        plan.run_array_observed(ArrayInput::F64(&input), dims, Mode::Optimized, &mut limited)
            .is_ok()
    );
    assert_eq!(limited.records().len(), 1);
    assert_eq!(limited.dropped(), 4);
    assert!(
        plan.run_array_observed(
            ArrayInput::F64(&input),
            "invalid",
            Mode::Optimized,
            &mut limited
        )
        .is_err()
    );
    assert_eq!(limited.dropped(), 0);
    assert!(!limited.records()[0].succeeded);
    assert!(ArrayRecorder::new(CapturePolicy::default(), Classification::Public, 1).is_err());
}

fn compile_generated(source: &str, assertions: &str) {
    let dir = tempfile::tempdir().unwrap();
    let rust = dir.path().join("array.rs");
    let binary = dir.path().join("array");
    fs::write(
        &rust,
        format!("{source}\n#[test]\nfn parity() {{ {assertions} }}"),
    )
    .unwrap();
    let output = Command::new("rustc")
        .args(["--edition=2024", "--test", "-O"])
        .arg(&rust)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = Command::new(&binary).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn generated_variants_keep_results_and_first_failure() {
    let plan = Program::parse(ATTENTION).unwrap();
    let common = r#"
        let dims = "b=1,h=1,q=1,k=1,d=1,v=1";
        let xs = [1., 2., 3.];
        let fail = [f64::MAX, f64::MAX, f64::MAX];
        assert_eq!(kernel_dims(&xs, dims).unwrap(), "⟨result: [[[[3]]]]⟩");
        assert_eq!(kernel_dims(&fail, dims).unwrap_err(), "line 2: non-finite matrix product");
        let typed = kernel_dims_checked(&fail, dims).unwrap_err();
        assert_eq!(typed.class(), FailureClass::Arithmetic);
        assert!(typed.json().contains("\"operation\":\"attention\""));
    "#;
    for (mode, path) in [
        (NativePlan::Auto, "FusedAttention"),
        (NativePlan::Materialized, "SeparateAttention"),
    ] {
        let compiled_out = plan.rust_for(mode).unwrap();
        assert!(!compiled_out.contains("ArrayRecorder"));
        assert!(!compiled_out.contains("Instant"));
        compile_generated(&compiled_out, common);
        compile_generated(
            &plan.rust_array_observed(mode).unwrap(),
            &format!(
                r#"
            {common}
            let mut recorder = ArrayRecorder::for_public_metadata(8).unwrap();
            for input in [xs, fail] {{
                let observed = kernel_dims_observed(&input, dims, &mut recorder);
                assert_eq!(observed.as_ref().map_err(|error| error.to_string()), kernel_dims(&input, dims).as_ref().map_err(Clone::clone));
                assert_eq!(observed.as_ref().err().map(NativeFailure::json),
                           kernel_dims_checked(&input, dims).as_ref().err().map(NativeFailure::json));
                let records = recorder.records();
                assert_eq!(records.len(), 5);
                assert_eq!(records[4].path, ArrayPath::{path});
                assert_eq!(records[4].precision, ArrayPrecision::Float64);
                assert_eq!(records[4].succeeded, observed.is_ok());
                assert_eq!(records[4].failure_class, observed.as_ref().err().map(NativeFailure::class));
                if let Err(error) = observed {{ assert_eq!(error.class(), FailureClass::Arithmetic); }}
            }}
            let dims = "b=1,h=1,q=1,k=1,d=0,v=1";
            let rejected = kernel_dims_observed(&[3.], dims, &mut recorder).unwrap_err();
            assert_eq!(rejected.json(), kernel_dims_checked(&[3.], dims).unwrap_err().json());
            let record = recorder.records().last().unwrap();
            assert_eq!(record.path, ArrayPath::GuardRejected(ArrayGuard::NonemptyAttentionDepthAndKeys));
            assert_eq!(record.failure_class, Some(FailureClass::Bounds));
            let binding = kernel_dims_observed(&[3.], "b=1,h=1,q=1,k=1,d=1,v=1", &mut recorder).unwrap_err();
            assert_eq!(binding.class(), FailureClass::Precondition);
            assert!(binding.json().contains("\"counts\":{{\"unit\":\"elements\",\"observed\":1,\"permitted\":3}}"));
            assert_eq!(recorder.records().len(), 1);
            assert_eq!(recorder.records()[0].site, ArraySite::Bind);
        "#
            ),
        );
    }
    let plan = Program::parse(GUARD).unwrap();
    compile_generated(
        &plan.rust_array_observed(NativePlan::Auto).unwrap(),
        r#"
        let mut recorder = ArrayRecorder::for_public_metadata(8).unwrap();
        for input in [&[1., 2.][..], &[1., 2., 3., 4., 5., 6.]] {
            let observed = kernel_dims_observed(input, "", &mut recorder);
            let plain = kernel_dims_checked(input, "");
            assert_eq!(observed.as_ref().ok(), plain.as_ref().ok());
            assert_eq!(observed.as_ref().err().map(NativeFailure::json),
                       plain.as_ref().err().map(NativeFailure::json));
            let guard = recorder.records().last().unwrap();
            assert!(matches!(guard.site, ArraySite::Guard(_, _)));
            assert_eq!(guard.succeeded, plain.is_ok());
            assert_eq!(guard.failure_class, plain.as_ref().err().map(NativeFailure::class));
            if let Err(error) = observed {
                assert!(error.to_string().contains("3 conflicts with 1"));
                assert_eq!(error.class(), FailureClass::Bounds);
            }
        }
        "#,
    );
}

#[test]
fn observes_reuse_without_recounting_the_selected_work() {
    let plan = Program::parse(REUSED).unwrap();
    let input = [1, 2, 3, 4, 5, 6];
    let mut recorder = recorder(16);
    for (mode, native, path, count) in [
        (Mode::Optimized, NativePlan::Auto, ArrayPath::View, 1),
        (
            Mode::Reference,
            NativePlan::Materialized,
            ArrayPath::Materialized,
            2,
        ),
    ] {
        let result = plan.run_array_observed(ArrayInput::Int(&input), "", mode, &mut recorder);
        assert_eq!(result.unwrap(), plan.run_dims(&input, "").unwrap());
        let records = recorder.records();
        assert_eq!(records.iter().filter(|r| r.path == path).count(), count);
        let mut reused = 0;
        for record in records {
            if let ArrayPath::Reused { from } = record.path {
                let ArraySite::Step(to) = record.site else {
                    panic!("reuse outside a step")
                };
                assert!(from < to);
                assert!(
                    records
                        .iter()
                        .any(|producer| producer.site == ArraySite::Step(from)
                            && !matches!(producer.path, ArrayPath::Reused { .. }))
                );
                reused += 1;
            }
        }
        assert_eq!(reused > 0, count == 1);
        compile_generated(
            &plan.rust_array_observed(native).unwrap(),
            &format!(
                r#"
            let mut recorder = ArrayRecorder::for_public_metadata(16).unwrap();
            let input = [1, 2, 3, 4, 5, 6];
            let observed = kernel_dims_observed(&input, "", &mut recorder).unwrap();
            assert_eq!(observed, kernel_dims(&input, "").unwrap());
            let records = recorder.records();
            assert_eq!(records.iter().filter(|r| r.path == ArrayPath::{path:?}).count(), {count});
            let reused = records.iter().filter(|r| matches!(r.path, ArrayPath::Reused {{ .. }})).count();
            assert_eq!(reused, {reused});
        "#
            ),
        );
    }
}

#[test]
fn observed_slice_and_compact_use_logical_elements_in_both_runtimes() {
    let plan = Program::parse(
        "f : Matrix Int m 3 → ⟨rows: Vec Int 3 ∥ columns: Vec Int 2 ∥ empty: Int⟩
f(x) ←
  rows ← x → sliceAxis 0 1 3
  totals ← rows → sumAxis 0
  columns ← rows → sliceAxis 1 1 3 → compact → sumAxis 0
  empty ← rows → sliceAxis 0 2 2 → sum
  ⟨rows: totals ∥ columns: columns ∥ empty: empty⟩",
    )
    .unwrap();
    let mut recorder = recorder(16);
    let input = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let paths = [
        ArrayPath::Direct,
        ArrayPath::Direct,
        ArrayPath::View,
        ArrayPath::DenseReduction,
        ArrayPath::View,
        ArrayPath::Materialized,
        ArrayPath::DenseReduction,
        ArrayPath::View,
        ArrayPath::Empty,
    ];
    let expected = "⟨rows: [11, 13, 15], columns: [13, 15], empty: 0⟩";
    assert_eq!(
        plan.run_array_observed(ArrayInput::Int(&input), "", Mode::Optimized, &mut recorder)
            .as_deref(),
        Ok(expected)
    );
    assert_eq!(
        recorder
            .records()
            .iter()
            .map(|r| r.path)
            .collect::<Vec<_>>(),
        paths
    );
    let failure = plan
        .run_array_observed(
            ArrayInput::Int(&input[..6]),
            "",
            Mode::Optimized,
            &mut recorder,
        )
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::Bounds);
    assert_eq!(failure.operation.as_deref(), Some("sliceAxis"));
    assert_eq!(recorder.records().len(), 3);
    assert_eq!(
        recorder.records()[2].path,
        ArrayPath::GuardRejected(ArrayGuard::ValidSliceRange)
    );
    assert_eq!(
        recorder.records()[2].failure_class,
        Some(FailureClass::Bounds)
    );

    compile_generated(
        &plan.rust_array_observed(NativePlan::Auto).unwrap(),
        &format!(
            r#"
            let input = {input:?};
            let mut recorder = ArrayRecorder::for_public_metadata(16).unwrap();
            let observed = kernel_dims_observed(&input, "", &mut recorder).unwrap();
            assert_eq!(observed, {expected:?});
            assert_eq!(observed, kernel_dims_checked(&input, "").unwrap());
            let paths = recorder.records().iter().map(|r| r.path).collect::<Vec<_>>();
            assert_eq!(paths, [{expected_paths}]);
            let failure = kernel_dims_observed(&input[..6], "", &mut recorder).unwrap_err();
            assert_eq!(failure.json(), kernel_dims_checked(&input[..6], "").unwrap_err().json());
            assert!(failure.json().contains("\"operation\":\"sliceAxis\""));
            assert_eq!(recorder.records().len(), 3);
            let last = &recorder.records()[2];
            assert_eq!(last.path, ArrayPath::GuardRejected(ArrayGuard::ValidSliceRange));
            assert_eq!(last.failure_class, Some(FailureClass::Bounds));
            "#,
            expected_paths = paths.map(|path| format!("ArrayPath::{path:?}")).join(",")
        ),
    );
}

#[test]
fn observed_specializations_record_each_call_and_its_actual_path() {
    let source = "main : Matrix Int 1 1 × Matrix Int 1 1 × Matrix Int 1 1 → ⟨a: Matrix Int 1 1 ∥ b: Matrix Int 1 1 ∥ again: Matrix Int 1 1⟩
project : Matrix Int 1 1 × Matrix Int 1 1 → Matrix Int 1 1
project(w,x) ← x @ w
main(a,b,x) ← ⟨a: project(a,x) ∥ b: project(b,x) ∥ again: project(a,x)⟩";
    let plan = Program::parse(source).unwrap();
    let rust = plan.rust_array_observed(NativePlan::Auto).unwrap();
    assert_eq!(rust.matches("fn helper_").count(), 1);
    compile_generated(
        &rust,
        r#"
        let mut recorder = ArrayRecorder::for_public_metadata(16).unwrap();
        let value = kernel_dims_observed(&[2, 3, 5], "", &mut recorder).unwrap();
        assert_eq!(value, "⟨a: [[10]], b: [[15]], again: [[10]]⟩");
        let steps = &recorder.records()[4..];
        assert_eq!(steps.len(), 3);
        assert_eq!((steps[0].site, steps[0].path), (ArraySite::Step(3), ArrayPath::ColumnProduct));
        assert_eq!((steps[1].site, steps[1].path), (ArraySite::Step(4), ArrayPath::ColumnProduct));
        assert_eq!((steps[2].site, steps[2].path), (ArraySite::Step(5), ArrayPath::Reused { from: 3 }));

        let input = [2, i64::MAX, 5];
        let failure = kernel_dims_observed(&input, "", &mut recorder).unwrap_err();
        assert_eq!(failure.json(), kernel_dims_checked(&input, "").unwrap_err().json());
        let steps = &recorder.records()[4..];
        assert_eq!(steps.len(), 2);
        assert!(steps[0].succeeded);
        assert_eq!(steps[1].site, ArraySite::Step(4));
        assert_eq!(steps[1].path, ArrayPath::CheckedProduct);
        assert_eq!(steps[1].fallback, Some(ArrayFallback::ArithmeticBound));
        assert_eq!(steps[1].failure_class, Some(FailureClass::Arithmetic));
        "#,
    );
}

#[test]
fn recorded_reshape_checks_logical_slice_length_before_and_after_compact() {
    let plan = Program::parse(
        "f : Matrix Int b*c 3 × Vec Int b → ⟨view: Matrix Int b _ ∥ packed: Matrix Int b _⟩
f(x,witness) ←
  window ← x → sliceAxis 1 1 3
  view ← window → reshape [b,_]
  packed ← window → compact → reshape [b,_]
  ⟨view: view ∥ packed: packed⟩",
    )
    .unwrap();
    let input = (1..=20).collect::<Vec<i64>>();
    let dims = "b=2";
    let empty_dims = "b=0,c=3";
    let expected = "⟨view: [[2, 3, 5, 6, 8, 9], [11, 12, 14, 15, 17, 18]], packed: [[2, 3, 5, 6, 8, 9], [11, 12, 14, 15, 17, 18]]⟩";
    let paths = [
        ArrayPath::Direct,
        ArrayPath::Direct,
        ArrayPath::Direct,
        ArrayPath::View,
        ArrayPath::Direct,
        ArrayPath::Materialized,
        ArrayPath::Direct,
    ];
    let mut recorder = recorder(16);
    for mode in [Mode::Optimized, Mode::Reference] {
        assert_eq!(
            plan.run_array_observed(ArrayInput::Int(&input), dims, mode, &mut recorder)
                .unwrap(),
            expected
        );
        assert_eq!(
            recorder
                .records()
                .iter()
                .map(|r| r.path)
                .collect::<Vec<_>>(),
            paths
        );
        let failure = plan
            .run_array_observed(ArrayInput::Int(&[]), empty_dims, mode, &mut recorder)
            .unwrap_err();
        assert_eq!(failure.class, FailureClass::Bounds);
        assert_eq!(failure.operation.as_deref(), Some("reshape"));
        assert!(failure.to_string().contains("zero divisor"));
        assert_eq!(recorder.records().len(), 5);
        assert_eq!(
            recorder.records()[4].failure_class,
            Some(FailureClass::Bounds)
        );
    }
    compile_generated(
        &plan.rust_array_observed(NativePlan::Auto).unwrap(),
        &format!(
            r#"
            let mut recorder = ArrayRecorder::for_public_metadata(16).unwrap();
            assert_eq!(kernel_dims_observed(&{input:?}, {dims:?}, &mut recorder).unwrap(), {expected:?});
            assert_eq!(kernel_dims_checked(&{input:?}, {dims:?}).unwrap(), {expected:?});
            let paths = recorder.records().iter().map(|r| r.path).collect::<Vec<_>>();
            assert_eq!(paths, [{expected_paths}]);
            let failure = kernel_dims_observed(&[], {empty_dims:?}, &mut recorder).unwrap_err();
            assert_eq!(failure.json(), kernel_dims_checked(&[], {empty_dims:?}).unwrap_err().json());
            assert!(failure.json().contains("zero divisor"));
            assert_eq!(recorder.records().len(), 5);
            "#,
            expected_paths = paths.map(|path| format!("ArrayPath::{path:?}")).join(",")
        ),
    );
}

#[test]
fn observes_mapping_as_one_step_including_empty_and_failing_callbacks() {
    let plan = Program::parse(
        "f : Matrix Int m 2 → Matrix Int m 2
inc(x) ← x + 1
row(x) ← map(inc,x)
f(x) ← mapRows(row,x)",
    )
    .unwrap();
    let cases = [
        (&[1, 2, 3, 4][..], "m=2", ArrayPath::Direct, None),
        (&[][..], "m=0", ArrayPath::Empty, None),
        (
            &[i64::MAX, 0][..],
            "m=1",
            ArrayPath::Direct,
            Some(FailureClass::Arithmetic),
        ),
    ];
    let mut recorder = recorder(8);
    let mut generated_cases = String::new();
    for (input, dims, path, class) in cases {
        let observed =
            plan.run_array_observed(ArrayInput::Int(input), dims, Mode::Optimized, &mut recorder);
        assert_eq!(
            observed.as_ref().map_err(ToString::to_string),
            plan.run_dims(input, dims).as_ref().map_err(Clone::clone),
        );
        let records = recorder.records();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].site, ArraySite::Bind);
        assert_eq!(records[1].site, ArraySite::Input(0));
        let map = &records[2];
        assert!(matches!(map.site, ArraySite::Step(_)));
        assert_eq!(map.path, path);
        assert_eq!(map.succeeded, class.is_none());
        assert_eq!(map.failure_class, class);
        generated_cases.push_str(&format!(
            "({input:?}.as_slice(), {dims:?}, ArraySite::{site:?}, ArrayPath::{path:?}),\n",
            site = map.site,
        ));
    }
    compile_generated(
        &plan.rust_array_observed(NativePlan::Auto).unwrap(),
        &format!(
            r#"
            let mut recorder = ArrayRecorder::for_public_metadata(8).unwrap();
            for (input, dims, site, path) in [{generated_cases}] {{
                let observed = kernel_dims_observed(input, dims, &mut recorder);
                let plain = kernel_dims_checked(input, dims);
                assert_eq!(observed.as_ref().ok(), plain.as_ref().ok());
                assert_eq!(observed.as_ref().err().map(NativeFailure::json),
                           plain.as_ref().err().map(NativeFailure::json));
                let records = recorder.records();
                assert_eq!(records.len(), 3);
                assert_eq!(records[0].site, ArraySite::Bind);
                assert_eq!(records[1].site, ArraySite::Input(0));
                assert_eq!(records[2].site, site);
                assert_eq!(records[2].path, path);
                assert_eq!(records[2].succeeded, plain.is_ok());
                assert_eq!(records[2].failure_class, plain.as_ref().err().map(NativeFailure::class));
            }}
            "#
        ),
    );
}

#[test]
fn native_maps_specialize_lambda_code_without_sharing_captures_or_rows() {
    let plan = Program::parse(
        "f : Matrix Int m 2 × Vec Int 1 × Vec Int 1 → ⟨a: Matrix Int m 2 ∥ b: Matrix Int m 2⟩
shift(k) ← row ↦ row + k + 1
f(x,a,b) ← ⟨a: mapRows(shift(a),x) ∥ b: x → mapRows(shift(b))⟩",
    )
    .unwrap();
    let input = [1, 2, 3, 4, 10, 20];
    let expected = "⟨a: [[12, 13], [14, 15]], b: [[22, 23], [24, 25]]⟩";
    assert_eq!(plan.run_dims(&input, "").unwrap(), expected);
    assert_eq!(plan.reference_dims(&input, "").unwrap(), expected);
    assert!(!plan.explain().contains("CPU forward shares"));
    for mode in [NativePlan::Auto, NativePlan::Materialized] {
        let rust = plan.rust_array_observed(mode).unwrap();
        assert_eq!(
            rust.matches("fn helper_").count(),
            usize::from(mode == NativePlan::Auto)
        );
        compile_generated(
            &rust,
            &format!(
                r#"
                let mut recorder = ArrayRecorder::for_public_metadata(6).unwrap();
                assert_eq!(kernel_dims_observed(&{input:?}, "", &mut recorder).unwrap(), {expected:?});
                assert_eq!(recorder.records().len(), 6);
                assert_eq!(recorder.dropped(), 0);
                assert_eq!(kernel_dims_observed(&[10,20], "m=0", &mut recorder).unwrap(),
                           "⟨a: [], b: []⟩");
                assert_eq!(recorder.records().len(), 6);
                assert!(recorder.records()[4..].iter().all(|r| r.path == ArrayPath::Empty));
                let input = [1,2,3,4,10,i64::MAX];
                let fail = kernel_dims_observed(&input, "", &mut recorder).unwrap_err();
                assert_eq!(fail.json(), kernel_dims_checked(&input, "").unwrap_err().json());
                assert_eq!(recorder.records().len(), 6);
                assert!(recorder.records()[4].succeeded);
                assert_eq!(recorder.records()[5].failure_class, Some(FailureClass::Arithmetic));
                "#
            ),
        );
    }
}

#[test]
fn observed_native_broadcast_preserves_zero_extent_with_a_dynamic_singleton() {
    let plan = Program::parse(
        "f : Matrix Real a 3 × Matrix Real b 3 → Matrix Real _ 3
f(x,y) ← x+y",
    )
    .unwrap();
    let dims = "a=0,b=1";
    let input = [1., 2., 3.];
    let mut recorder = recorder(8);
    let result = plan
        .run_array_observed(
            ArrayInput::F64(&input),
            dims,
            Mode::Optimized,
            &mut recorder,
        )
        .unwrap();
    assert_eq!(result, "⟨result: []⟩");
    assert_eq!(plan.real_outputs(&input, dims).unwrap()[0].shape, [0, 3]);
    assert_eq!(recorder.records().len(), 4);
    compile_generated(
        &plan.rust_array_observed(NativePlan::Auto).unwrap(),
        r#"
        let mut recorder = ArrayRecorder::for_public_metadata(8).unwrap();
        let dims = "a=0,b=1";
        let input = [1., 2., 3.];
        let result = kernel_dims_observed(&input, dims, &mut recorder).unwrap();
        assert_eq!(result, "⟨result: []⟩");
        assert_eq!(result, kernel_dims_checked(&input, dims).unwrap());
        assert_eq!(recorder.records().len(), 4);
        assert!(recorder.records()[3].succeeded);
        "#,
    );
}
