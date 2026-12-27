use tessera::{
    FailureClass, Value,
    observe::{
        CapturePolicy,
        Classification::{self, Public},
        Grant, Mode,
        values::{
            Authorization, Budget, Capture, Cost, Observation, Request, SetupError, Summary,
            ValueGrants,
        },
    },
};

const TRAINING: &str = include_str!("fixtures/passive-values/training.tes");
const FAILING: &str = include_str!("fixtures/passive-values/failing.tes");
const GRANTS: ValueGrants = ValueGrants {
    application: true,
    host: true,
    requester: true,
    destination: true,
};
const BUDGET: Budget = Budget {
    scan_bytes: 128,
    copy_bytes: 128,
};

fn source_grant() -> CapturePolicy {
    let grant = Grant::Source;
    CapturePolicy::new(grant, grant, grant, grant)
}

fn authorization() -> Authorization {
    Authorization::new(source_grant(), Public, Public, Public, GRANTS)
}

fn request(selector: &str, summary: Summary) -> Request<'_> {
    Request { selector, summary }
}

#[test]
fn captures_authored_bindings_without_changing_dispatch() {
    use Observation::*;
    use Summary::{MinMax, Scalar};
    let requests = [
        request("training.loss", Scalar),
        request("training.full", MinMax),
        request("training.copied", MinMax),
        request("helper.loss", Scalar),
        request("unused.bad", Scalar),
    ];
    let graph = tessera::parse(TRAINING).unwrap();
    assert_eq!(graph.obligations().len(), 1);
    let input = vec![8, -2, 5];
    let optimized = Capture::new(
        TRAINING,
        Mode::Optimized,
        authorization(),
        &requests,
        BUDGET,
    )
    .unwrap();
    let reference = Capture::new(
        TRAINING,
        Mode::Reference,
        authorization(),
        &requests,
        BUDGET,
    )
    .unwrap();
    assert_ne!(optimized.build_id(), reference.build_id());
    for (is_reference, capture, full, scan, copied) in [
        (false, &optimized, NotMaterialized, 16, 32),
        (true, &reference, IntRange { min: -2, max: 8 }, 40, 48),
    ] {
        let (result, report) = capture.run_with(input.clone(), Value::clone);
        assert_eq!(
            result.unwrap().fields,
            graph
                .run_with(input.clone(), is_reference, Value::clone)
                .unwrap()
                .fields
        );
        assert_eq!(
            report.observations,
            [
                Int { value: 11 },
                full,
                IntRange { min: -2, max: 5 },
                Int { value: 11 },
                Eliminated
            ]
        );
        assert_eq!(
            report.cost,
            Cost {
                scanned_bytes: scan,
                copied_bytes: copied,
                materialized_bytes: 0
            }
        );
    }
    let changed = TRAINING.replace("sum(xs)", "product(xs)");
    assert_ne!(
        optimized.build_id(),
        Capture::new(
            &changed,
            Mode::Optimized,
            authorization(),
            &requests,
            BUDGET
        )
        .unwrap()
        .build_id()
    );
}

#[test]
fn leaves_existing_checked_failures_and_later_values_untouched() {
    use Observation::{Int, NotReached};
    let requests = ["training.later", "training.loss", "training.bad"]
        .map(|selector| request(selector, Summary::Scalar));
    let graph = tessera::parse(FAILING).unwrap();
    for mode in [Mode::Optimized, Mode::Reference] {
        let capture = Capture::new(FAILING, mode, authorization(), &requests, BUDGET).unwrap();
        let (result, report) = capture.run_with(vec![3], Value::clone);
        let failure = result.err().unwrap();
        assert_eq!(failure.class, FailureClass::Arithmetic);
        assert_eq!(
            failure,
            graph
                .run_with_failure(vec![3], mode == Mode::Reference, Value::clone)
                .err()
                .unwrap()
        );
        assert_eq!(
            report.observations,
            [NotReached, Int { value: 3 }, NotReached]
        );
        assert_eq!(report.cost.copied_bytes, 8);
    }
}

#[test]
fn missing_and_ambiguous_are_preflight_errors() {
    let source = "helper(xs) ←\n  loss ← sum(xs)\n  loss\n\
                  training(xs) ←\n  other ← reverse(xs)\n  \
                  ⟨a: helper(xs) ∥ b: helper(other)⟩\n";
    for (selector, error) in [
        ("helper.loss", SetupError::Ambiguous(0)),
        ("training.unknown", SetupError::Missing(0)),
        ("unknown.loss", SetupError::Missing(0)),
        ("training.xs", SetupError::Missing(0)),
        ("training..other", SetupError::InvalidSelector(0)),
    ] {
        assert_eq!(
            Capture::new(
                source,
                Mode::Optimized,
                authorization(),
                &[request(selector, Summary::Scalar)],
                BUDGET
            )
            .err(),
            Some(error)
        );
    }
    let shared = source.replace("helper(other)", "helper(xs)");
    let capture = Capture::new(
        &shared,
        Mode::Optimized,
        authorization(),
        &[request("helper.loss", Summary::Scalar)],
        BUDGET,
    )
    .unwrap();
    let (_, report) = capture.run_with(vec![7], Value::clone);
    assert_eq!(report.observations, [Observation::Int { value: 7 }]);
}

#[test]
fn checks_presence_before_resolution_and_value_grant_before_cost() {
    const PRIVATE: i64 = 713_456_789_038_282_111;
    let requests = [
        request("training.loss", Summary::Scalar),
        request("unused.bad", Summary::Scalar),
    ];
    for authority in [
        Authorization::default(),
        Authorization::new(
            source_grant(),
            Classification::Unknown,
            Public,
            Public,
            GRANTS,
        ),
        Authorization::new(
            source_grant(),
            Public,
            Classification::Sensitive,
            Public,
            GRANTS,
        ),
    ] {
        assert_eq!(
            Capture::new(
                "invalid source",
                Mode::Optimized,
                authority,
                &requests,
                BUDGET
            )
            .err(),
            Some(SetupError::Withheld)
        );
    }
    for (classification, grants) in [
        (Classification::Secret, GRANTS),
        (Public.derived_with(Classification::Unknown), GRANTS),
        (
            Public,
            ValueGrants {
                application: false,
                ..GRANTS
            },
        ),
        (
            Public,
            ValueGrants {
                host: false,
                ..GRANTS
            },
        ),
        (
            Public,
            ValueGrants {
                requester: false,
                ..GRANTS
            },
        ),
        (
            Public,
            ValueGrants {
                destination: false,
                ..GRANTS
            },
        ),
    ] {
        let authority = Authorization::new(source_grant(), Public, Public, classification, grants);
        let capture =
            Capture::new(TRAINING, Mode::Optimized, authority, &requests, BUDGET).unwrap();
        let (result, report) = capture.run_with(vec![PRIVATE, 0, 1], Value::clone);
        assert!(result.is_ok());
        assert_eq!(report.observations, [Observation::Withheld; 2]);
        assert_eq!(report.cost, Cost::default());
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains(&PRIVATE.to_string()));
        assert!(!json.contains("training"));
    }
}

#[test]
fn charges_whole_scans_and_copies_before_reading_payloads() {
    use Observation::*;
    let source = "training(xs) ←\n  values ← reverse(xs)\n  loss ← sum(values)\n  loss\n";
    let requests = [
        request("training.loss", Summary::Scalar),
        request("training.values", Summary::MinMax),
        request("training.values", Summary::Scalar),
        request("training.values", Summary::MinMax),
    ];
    for (scan_bytes, copy_bytes, expected, cost) in [
        (
            23,
            16,
            [
                Int { value: 8 },
                BudgetExceeded,
                UnsupportedSummary,
                BudgetExceeded,
            ],
            (0, 8),
        ),
        (
            24,
            15,
            [
                Int { value: 8 },
                BudgetExceeded,
                UnsupportedSummary,
                BudgetExceeded,
            ],
            (0, 8),
        ),
        (
            24,
            16,
            [
                BudgetExceeded,
                IntRange { min: -2, max: 7 },
                UnsupportedSummary,
                BudgetExceeded,
            ],
            (24, 16),
        ),
    ] {
        let capture = Capture::new(
            source,
            Mode::Optimized,
            authorization(),
            &requests,
            Budget {
                scan_bytes,
                copy_bytes,
            },
        )
        .unwrap();
        for _ in 0..2 {
            let (result, report) = capture.run_with(vec![3, -2, 7], Value::clone);
            assert_eq!(result.unwrap().fields[0].1, Value::Int(8));
            assert_eq!(report.observations, expected);
            assert_eq!((report.cost.scanned_bytes, report.cost.copied_bytes), cost);
            assert_eq!(report.cost.materialized_bytes, 0);
        }
        let (_, report) = capture.run_with(vec![], Value::clone);
        assert_eq!(report.observations[1], Empty);
        assert_eq!(report.observations[3], Empty);
        assert_eq!(report.cost.scanned_bytes, 0);
    }
}

#[test]
fn refuses_effectful_source_without_binding_or_dispatching_a_provider() {
    let source = include_str!("fixtures/ordered-effects/app.tes");
    assert_eq!(
        Capture::new(
            source,
            Mode::Optimized,
            authorization(),
            &[request("main.first", Summary::Scalar)],
            BUDGET
        )
        .err(),
        Some(SetupError::UnsupportedSource)
    );
}

#[test]
fn aliases_can_resolve_to_input_but_products_are_not_assembled() {
    use Observation::{IntRange, NotMaterialized, NotReached};
    let source = "requires input nonempty\n\
                  training(xs) ←\n  inputAlias ← xs\n  packed ← (xs, xs)\n  sum xs\n";
    let requests = [
        request("training.inputAlias", Summary::MinMax),
        request("training.packed", Summary::MinMax),
    ];
    let capture =
        Capture::new(source, Mode::Optimized, authorization(), &requests, BUDGET).unwrap();
    let (rejected, report) = capture.run_with(vec![], Value::clone);
    assert_eq!(rejected.err().unwrap().class, FailureClass::Precondition);
    assert_eq!(report.observations, [NotReached, NotMaterialized]);
    assert_eq!(report.cost, Cost::default());
    let (accepted, report) = capture.run_with(vec![3, 1], Value::clone);
    assert!(accepted.is_ok());
    assert_eq!(
        report.observations,
        [IntRange { min: 1, max: 3 }, NotMaterialized]
    );
    assert_eq!(report.cost.materialized_bytes, 0);
}
