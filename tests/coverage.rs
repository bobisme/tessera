use tessera::{
    FailureClass,
    composite::Program,
    observe::{
        CapturePolicy, Classification,
        Grant::Metadata,
        coverage::{BranchKind, ContractCase, Coverage, PostconditionEvidence, ScalarCoverage},
    },
};

fn grant() -> CapturePolicy {
    CapturePolicy::new(Metadata, Metadata, Metadata, Metadata)
}

#[test]
fn only_executed_lazy_arms_count_and_a_taken_arm_can_fail() {
    let program = Program::parse(
        "f : Int → Int\nf(x) ← if x < 0 then (if quotient(1, x + 1) = 0 then 8 else 9) else x",
    )
    .unwrap();
    assert!(ScalarCoverage::new(&program, grant(), Classification::Sensitive).is_err());
    let mut coverage = ScalarCoverage::new(&program, grant(), Classification::Public).unwrap();
    let initial = coverage.report();
    assert_eq!(initial.functions.raw, 1);
    assert_eq!(initial.branch_arms.raw, 4);
    assert_eq!(initial.branch_arms.eligible, 4);
    assert_eq!(initial.branch_arms.reached, 0);
    let expressions = initial.expressions.raw;
    let raw = "0";
    assert_eq!(
        coverage.run(raw).unwrap(),
        program.run_scalars(raw, false).unwrap()
    );
    let r = coverage.report();
    assert_eq!(r.branch_arms.reached, 1);
    assert_eq!(r.expressions.raw, expressions);
    assert!(r.expressions.reached < expressions);
    let [inner, outer] = r.branches else {
        panic!("expected nested ifs")
    };
    assert_eq!(outer.arms[1].taken.value, 1);
    assert_eq!(inner.arms[0].taken.value + inner.arms[1].taken.value, 0);

    let failure = coverage.run("-1").unwrap_err();
    assert_eq!(failure, program.run_scalars("-1", false).unwrap_err());
    let r = coverage.report();
    assert_eq!(
        r.entry_body.failure_classes[&FailureClass::Arithmetic].value,
        1
    );
    let [inner, outer] = r.branches else {
        panic!("expected nested ifs")
    };
    assert_eq!(outer.arms[0].taken.value, 1);
    assert_eq!(inner.arms[0].taken.value + inner.arms[1].taken.value, 0);
    let outer_expr = r
        .expression_sites
        .iter()
        .find(|e| e.slot == outer.slot)
        .unwrap();
    assert_eq!(outer_expr.counts.failures.value, 1);
    assert_eq!(outer_expr.counts.unfinished.value, 0);
    assert_eq!(coverage.report().result_validation.attempts.value, 1);

    coverage.run("-3").unwrap();
    coverage.run("-2").unwrap();
    assert_eq!(coverage.report().branch_arms.reached, 4);
    assert_eq!(
        coverage.run("invalid").unwrap_err().class,
        FailureClass::Precondition
    );
    assert_eq!(coverage.report().entry_body.attempts.value, 4);
    coverage.mark_loss();
    assert!(coverage.report().lower_bound);
}

#[test]
fn logical_and_chain_gates_follow_short_circuiting() {
    let program =
        Program::parse("f : Int → Bool\nf(n) ← n < 0 or (n > 0 and 1 < n <= 2 != quotient(n, n))")
            .unwrap();
    let mut coverage = ScalarCoverage::new(&program, grant(), Classification::Public).unwrap();
    for raw in ["-1", "0", "1", "2", "3"] {
        assert_eq!(
            coverage.run(raw).unwrap(),
            program.run_scalars(raw, false).unwrap()
        );
    }
    let r = coverage.report();
    let arms = |kind, decision| {
        r.branches
            .iter()
            .find(|b| b.kind == kind && b.decision == decision)
            .unwrap()
            .arms
            .each_ref()
            .map(|a| (a.condition, a.taken.value))
    };
    assert_eq!(arms(BranchKind::Or, 0), [(false, 4), (true, 1)]);
    assert_eq!(arms(BranchKind::And, 0), [(true, 3), (false, 1)]);
    assert_eq!(arms(BranchKind::ComparisonLink, 0), [(true, 2), (false, 1)]);
    assert_eq!(arms(BranchKind::ComparisonLink, 1), [(true, 1), (false, 1)]);
    assert_eq!(r.branch_arms.reached, r.branch_arms.raw);
    let result = r
        .expression_sites
        .last()
        .unwrap()
        .condition
        .as_ref()
        .unwrap();
    assert_eq!((result.true_count.value, result.false_count.value), (2, 3));
}

#[test]
fn strict_where_is_not_a_lazy_branch() {
    let program =
        Program::parse("f : Bool → Int\nf(flag) ← where(flag, quotient(1, 0), 1)").unwrap();
    let mut coverage = ScalarCoverage::new(&program, grant(), Classification::Public).unwrap();
    assert_eq!(
        coverage.run("false").unwrap_err().class,
        FailureClass::Arithmetic
    );
    let r = coverage.report();
    assert_eq!(r.branch_arms.raw, 0);
    assert_eq!(r.expression_sites.last().unwrap().counts.attempts.value, 0);
}

#[test]
fn source_coverage_counts_a_folded_control_and_its_selected_steps() {
    let program = Program::parse(include_str!("fixtures/optional-folding.tes")).unwrap();
    assert!(program.explain().contains("folded if to 42"));
    let mut coverage = ScalarCoverage::new(&program, grant(), Classification::Public).unwrap();
    assert_eq!(coverage.run("0"), program.run_scalars("0", false));
    let report = coverage.report();
    let [folded, dynamic] = report.branches else {
        panic!("expected two ifs");
    };
    for branch in [folded, dynamic] {
        assert_eq!(branch.arms.each_ref().map(|arm| arm.taken.value), [1, 0]);
    }
    assert!(report.expression_sites.iter().any(|site| {
        site.operation == "multiply" && site.slot < folded.slot && site.counts.attempts.value == 1
    }));
    assert_eq!(coverage.run("1"), program.run_scalars("1", false));
    let report = coverage.report();
    let quotients = report
        .expression_sites
        .iter()
        .filter(|site| site.operation == "quotient")
        .map(|site| site.counts.failures.value)
        .collect::<Vec<_>>();
    assert_eq!(quotients, [0, 1]);
}

#[test]
fn contracts_distinguish_vacuity_skips_errors_and_proof_backed_checks() {
    let graph = tessera::parse(
        "requires input nonempty\n\
         requires input length ≥ 1\n\
         ensures result length = 2\n\
         ensures result nondecreasing\n\
         ensures helper.result nondecreasing\n\
         helper(xs) ← sort xs\n\
         f(xs) ← helper(xs → take 2)",
    )
    .unwrap();
    let mut coverage = Coverage::new(&graph, grant(), Classification::Public).unwrap();
    assert_eq!(
        coverage.report().postcondition_evidence,
        PostconditionEvidence::NoRuns
    );
    let (result, recording) = coverage
        .with_trace(grant(), Classification::Public, 1)
        .unwrap()
        .run_with(vec![], Clone::clone);
    assert!(result.is_err());
    assert!(!recording.trailer.collection_complete);
    assert!(!coverage.report().lower_bound);
    assert_eq!(
        coverage.report().postcondition_evidence,
        PostconditionEvidence::NoAdmittedInputs
    );
    assert_eq!(coverage.report().functions.reached, 0);
    assert!(coverage.run_with(vec![1], Clone::clone).is_err());
    assert_eq!(
        coverage.report().postcondition_evidence,
        PostconditionEvidence::NoBodyReturns
    );
    coverage.run_with(vec![2, 1], Clone::clone).unwrap();
    let r = coverage.report();
    assert_eq!(r.postcondition_evidence, PostconditionEvidence::Evaluated);
    assert_eq!(
        (
            r.contract_inventory.reached,
            r.contract_inventory.eligible,
            r.contract_inventory.raw
        ),
        (4, 4, 5)
    );
    assert_eq!(r.entry_body.attempts.value, 2);
    let antecedent = r.implication_antecedent.unwrap();
    assert_eq!(
        (
            antecedent.attempts.value,
            antecedent.successes.value,
            antecedent.failures.value
        ),
        (3, 2, 1)
    );
    let ContractCase::Runtime { skipped } = &r.contract_cases[1] else {
        panic!("expected runtime check")
    };
    assert_eq!(skipped.earlier_clause_failed.value, 1);
    let ContractCase::Runtime { skipped } = &r.contract_cases[3] else {
        panic!("expected runtime check")
    };
    assert_eq!(
        (skipped.admission_rejected.value, skipped.body_failed.value),
        (1, 1)
    );
    assert!(matches!(
        r.contract_cases[4],
        ContractCase::ProofBacked { .. }
    ));
    assert!(r.contracts[4].is_none());
}

#[test]
fn failed_postcondition_skips_later_postconditions() {
    let graph = tessera::parse("ensures result nondecreasing\nensures result distinct\nf(xs) ← xs")
        .unwrap();
    let mut coverage = Coverage::new(&graph, grant(), Classification::Public).unwrap();
    assert_eq!(
        coverage
            .run_with(vec![2, 1], Clone::clone)
            .err()
            .unwrap()
            .class,
        FailureClass::Postcondition
    );
    let r = coverage.report();
    assert_eq!(r.entry_body.successes.value, 1);
    assert_eq!(
        r.contracts[0].as_ref().unwrap().failure_classes[&FailureClass::Postcondition].value,
        1
    );
    let ContractCase::Runtime { skipped } = &r.contract_cases[1] else {
        panic!("expected runtime check")
    };
    assert_eq!(skipped.earlier_clause_failed.value, 1);
    assert_eq!(r.contracts[1].as_ref().unwrap().attempts.value, 0);
    assert!(r.implication_antecedent.is_none());
}

#[test]
fn an_undefined_contract_oracle_is_not_a_verdict() {
    let graph = tessera::parse("ensures result sum-of input\nf(xs) ← length xs").unwrap();
    let mut coverage = Coverage::new(&graph, grant(), Classification::Public).unwrap();
    let failure = coverage
        .run_with(vec![i64::MAX, 1], Clone::clone)
        .err()
        .unwrap();
    assert_eq!(failure.class, FailureClass::PredicateEvaluation);
    let report = coverage.report();
    assert_eq!(
        report.postcondition_evidence,
        PostconditionEvidence::NoVerdict
    );
    assert_eq!(report.entry_body.successes.value, 1);
    let clause = report.contracts[0].as_ref().unwrap();
    assert_eq!(clause.attempts.value, 1);
    assert_eq!(
        clause.failure_classes[&FailureClass::PredicateEvaluation].value,
        1
    );
}
