use tessera::{
    FailureClass,
    composite::Program,
    observe::{
        CapturePolicy, Classification, Grant, Mode,
        arrays::{ArrayFallback, ArrayInput, ArrayPath, ArraySite},
        coverage::{ArrayCoverage, BoundaryCase},
    },
};

include!("support/typed.rs");

fn coverage(program: &Program, mode: Mode) -> ArrayCoverage<'_> {
    let grant = Grant::Metadata;
    ArrayCoverage::new(
        program,
        mode,
        CapturePolicy::new(grant, grant, grant, grant),
        Classification::Public,
    )
    .unwrap()
}

#[test]
fn product_evidence_distinguishes_shape_tile_fallback_and_overflow() {
    use BoundaryCase::{Empty, Overflow, Singleton, Unaligned};
    let program = parse_typed(include_str!("../examples/matmul.tes")).unwrap();
    let mut coverage = coverage(&program, Mode::Optimized);
    assert_eq!(coverage.report().boundary_cases.reached, 0);
    for (input, dims) in [
        (&[][..], "m=2,k=0,n=2"),
        (&[1; 4 + 15][..], "m=4,k=1,n=15"),
        (&[1; 4 + 16][..], "m=4,k=1,n=16"),
        (&[i64::MAX, 2][..], "m=1,k=1,n=1"),
        (&[1][..], "m=1,k=1,n=1"),
    ] {
        assert_eq!(
            coverage
                .run(ArrayInput::Int(input), dims)
                .map_err(|error| error.to_string()),
            program.run_dims(input, dims),
        );
    }
    let report = coverage.report();
    let product = report
        .sites
        .iter()
        .find(|site| site.operation == "matmul")
        .unwrap();
    let counts = product.counts.as_ref().unwrap();
    assert_eq!(
        (
            counts.attempts.value,
            counts.successes.value,
            counts.failures.value
        ),
        (4, 3, 1)
    );
    assert_eq!(counts.failure_classes[&FailureClass::Arithmetic].value, 1);
    assert_eq!(product.boundaries[&Empty].value, 1);
    assert_eq!(product.boundaries[&Singleton].value, 3);
    assert_eq!(product.boundaries[&Unaligned].value, 1);
    assert_eq!(product.boundaries[&Overflow].value, 1);
    assert!(product.variants.iter().any(|variant| {
        variant.path == ArrayPath::CheckedProduct
            && variant.fallback == Some(ArrayFallback::ArithmeticBound)
            && variant.attempts.value == 1
    }));
    let json = serde_json::to_value(report).unwrap();
    assert_eq!(json["target"], "cpu_array_interpreter");
    assert_eq!(json["precision"], "Int64");
}

#[test]
fn records_only_reached_guards_and_counts_replayed_paths_once() {
    let program = parse_typed(
        "f : Matrix F32 m 2 → Matrix F32 m 2
fixed : Matrix F32 3 2 → Matrix F32 3 2
fixed(x) ← x
f(x) ← fixed(x)",
    )
    .unwrap();
    let mut guarded = coverage(&program, Mode::Reference);
    assert!(guarded.run(ArrayInput::F32(&[1., 2.]), "").is_err());
    guarded.run(ArrayInput::F32(&[1.; 6]), "").unwrap();
    let report = guarded.report();
    let guard = report
        .sites
        .iter()
        .find(|site| matches!(site.site, ArraySite::Guard(..)))
        .unwrap();
    assert_eq!(guard.boundaries[&BoundaryCase::Incompatible].value, 1);
    assert_eq!(guard.counts.as_ref().unwrap().attempts.value, 2);

    let program = parse_typed(
        "f : Matrix Int m n → Vec Int n
f(x) ← x → sumAxis 0",
    )
    .unwrap();
    let mut reduction = coverage(&program, Mode::Optimized);
    assert_eq!(
        reduction
            .run(ArrayInput::Int(&[i64::MAX, 0, 1, 0]), "m=2,n=2")
            .unwrap_err()
            .class,
        FailureClass::Arithmetic,
    );
    let report = reduction.report();
    let site = report
        .sites
        .iter()
        .find(|site| site.operation == "sumAxis")
        .unwrap();
    assert_eq!(site.counts.as_ref().unwrap().attempts.value, 1);
    assert_eq!(site.boundaries[&BoundaryCase::Overflow].value, 1);
    assert_eq!(site.variants[0].path, ArrayPath::DenseReduction);
    assert_eq!(site.variants[1].path, ArrayPath::StridedReduction);
    assert_eq!(
        site.variants[1].fallback,
        Some(ArrayFallback::CheckedReplay)
    );
}

#[test]
fn empty_map_counts_one_physical_site_and_no_callback_hits() {
    let program = parse_typed(
        "f : Matrix Int m 2 → Matrix Int m 2
inc(x) ← x + 1
row(x) ← map(inc,x)
f(x) ← mapRows(row,x)",
    )
    .unwrap();
    assert!(
        ArrayCoverage::new(
            &program,
            Mode::Reference,
            CapturePolicy::default(),
            Classification::Public,
        )
        .is_err()
    );
    let mut coverage = coverage(&program, Mode::Reference);
    coverage.run(ArrayInput::Int(&[]), "m=0").unwrap();
    coverage.run(ArrayInput::Int(&[0, 1]), "m=1").unwrap();
    let report = coverage.report();
    assert_eq!(report.physical_sites.eligible, 3);
    assert!(report.physical_sites.raw > report.physical_sites.eligible);
    let map = report
        .sites
        .iter()
        .find(|site| site.operation == "map result" && site.counts.is_some())
        .unwrap();
    assert_eq!(map.boundaries[&BoundaryCase::Empty].value, 1);
    assert_eq!(map.boundaries[&BoundaryCase::Singleton].value, 1);
    assert!(
        report
            .sites
            .iter()
            .filter(|site| site.exclusion.is_some())
            .all(|site| site.counts.is_none())
    );
}
