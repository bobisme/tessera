use tessera::{
    FailureClass,
    composite::Program,
    memory::{Budget, Domain, payload_bytes},
};

#[test]
fn aliases_and_delayed_release_charge_each_owner_once() {
    let budget = Budget::new(6144);
    let first = budget.acquire(Domain::Reservation, &[1024], 4).unwrap();
    let views = vec![first.clone(); 10];
    first.commit(Domain::Device).unwrap();
    assert!(views[0].commit(Domain::Host).is_err());
    let pending = views[3].clone();
    drop(first);
    drop(views);
    let stage = budget.acquire(Domain::Staging, &[256], 4).unwrap();
    let scratch = budget.acquire(Domain::Workspace, &[128], 8).unwrap();
    assert!(budget.acquire(Domain::Host, &[1], 1).is_err());
    let usage = budget.report();
    assert_eq!(usage.total.peak, 6144);
    assert_eq!(usage.device.live, 4096);
    assert_eq!(usage.reservation.live, 0);
    assert_eq!(usage.reservation.peak, 4096);
    assert_eq!(usage.workspace.live, 1024);
    assert_eq!(usage.staging.live, 1024);
    drop(pending);
    assert_eq!(budget.report().total.live, 2048);
    drop((scratch, stage));
    assert_eq!(budget.report().total.live, 0);
    assert_eq!(payload_bytes(&[0, 3], 4).unwrap(), 0);
    assert!(payload_bytes(&[0, usize::MAX], 4).is_err());
    assert!(payload_bytes(&[usize::MAX / 4 + 1, 4], 1).is_err());
    assert!(payload_bytes(&[isize::MAX as usize], 2).is_err());
}

#[test]
fn last_use_reuses_private_payload_but_retained_states_keep_their_values() {
    let data = [-3.; 1024];
    for (result, body, peak, reused, retained) in [
        ("Vec F32 n", "b", 4096, 2, 0),
        ("⟨a: Vec F32 n ∥ b: Vec F32 n⟩", "⟨a: a ∥ b: b⟩", 8192, 1, 1),
    ] {
        let graph = Program::parse(&format!(
            "f : Vec F32 n → {result}\nf(x) ←\n  a ← x → abs\n  b ← a → sign\n  {body}"
        ))
        .unwrap();
        let off = Budget::new(12288);
        let on = Budget::new(peak).with_reuse();
        let baseline = graph.run_f32_budgeted(&data, "", &off).unwrap();
        assert_eq!(graph.run_f32_budgeted(&data, "", &on).unwrap(), baseline);
        assert_eq!(off.report().host.peak, 12288);
        assert_eq!(off.report().reuse.disabled, 2);
        assert_eq!(on.report().host.peak, peak);
        assert_eq!(on.report().reuse.reused, reused);
        assert_eq!(on.report().reuse.retained, retained);
        assert_eq!(on.report().host.live, 0);
    }
    assert_eq!(data, [-3.; 1024]);
}

#[test]
fn live_prefix_and_partially_failed_updates_preserve_originals() {
    let graph = Program::parse(
        "f : Vec Int n → ⟨prefix: Vec Int 2 ∥ y: Vec Int n⟩
f(x) ←
  prefix ← x → sliceAxis 0 0 2
  y ← x → abs
  ⟨prefix: prefix ∥ y: y⟩",
    )
    .unwrap();
    let data = [-1, -2, -3];
    let budget = Budget::new(48).with_reuse();
    assert_eq!(
        graph.run_int_budgeted(&data, "", &budget).unwrap(),
        graph.run_dims(&data, "").unwrap()
    );
    assert_eq!(budget.report().reuse.shared_or_pending, 1);
    assert_eq!(budget.report().host.peak, 48);

    let graph = Program::parse("f : Matrix Int 1 n → Matrix Int 1 n\nf(x) ← x → abs").unwrap();
    let before = [-3, i64::MIN];
    let failed = Budget::new(16).with_reuse();
    let error = graph.run_int_budgeted(&before, "", &failed).unwrap_err();
    assert_eq!(error.class, FailureClass::Arithmetic);
    assert!(error.message.contains("logical index 1"), "{error}");
    assert_eq!(
        error,
        graph
            .run_int_budgeted(&before, "", &Budget::new(32))
            .unwrap_err()
    );
    assert_eq!(before, [-3, i64::MIN]);
    assert_eq!(failed.report().total.live, 0);
}

#[test]
fn second_f32_owner_is_refused_before_allocation() {
    let graph = Program::parse("f : Vec F32 n → Vec F32 n\nf(x) ← x → abs").unwrap();
    let xs = [-1.; 1024];
    let budget = Budget::new(6144);
    let error = graph.run_f32_budgeted(&xs, "", &budget).unwrap_err();
    assert_eq!(error.class, FailureClass::ResourceLimit);
    let counts = error.counts.unwrap();
    assert_eq!((counts.observed, counts.permitted), (8192, 6144));
    assert_eq!(error.declaration.unwrap().line, 2);
    assert_eq!(budget.report().host.peak, 4096);
    assert_eq!(budget.report().total.live, 0);
    let budget = Budget::new(8192);
    assert_eq!(
        graph.run_f32_budgeted(&xs, "", &budget),
        Ok(graph.run_f32(&xs, "").unwrap())
    );
    assert_eq!(budget.report().total.peak, 8192);
    assert_eq!(budget.report().total.live, 0);
}

#[test]
fn views_share_storage_and_noncontiguous_flatten_charges_a_copy() {
    for (pipeline, peak) in [("reshape [3,2] → flatten", 48), ("transpose → flatten", 96)] {
        let graph = Program::parse(&format!(
            "f : Matrix Int 2 3 → Vec Int _\nf(x) ← x → {pipeline}"
        ))
        .unwrap();
        let xs = [1, 2, 3, 4, 5, 6];
        let budget = Budget::new(peak);
        assert_eq!(
            graph.run_int_budgeted(&xs, "", &budget),
            Ok(graph.run_dims(&xs, "").unwrap())
        );
        assert_eq!(budget.report().host.peak, peak);
        assert_eq!(budget.report().host.live, 0);
    }
    let g = Program::parse("f : Matrix Int 1 1 → Matrix Int 1 1\nf(x) ← x + x").unwrap();
    let budget = Budget::new(16);
    let err = g.run_int_budgeted(&[i64::MAX], "", &budget).unwrap_err();
    assert_eq!(err.class, FailureClass::Arithmetic, "{err}");
    assert_eq!(budget.report().total.live, 0);
}

#[test]
fn slice_lease_charges_one_owner_and_compact_charges_only_the_slice() {
    let source = "f : Vec F32 n → Vec F32 2\nf(x) ← x → sliceAxis 0 7 9";
    let data = [1.; 1024];
    let budget = Budget::new(4096);
    let view = Program::parse(source).unwrap();
    assert_eq!(
        view.run_f32_budgeted(&data, "", &budget).as_deref(),
        Ok("⟨result: [1, 1]⟩")
    );
    assert_eq!(budget.report().total.peak, 4096);
    let error = view.run_f32_budgeted(&data[..8], "", &budget).unwrap_err();
    assert_eq!(error.class, FailureClass::Bounds);
    assert_eq!(
        error,
        view.run_f32_with_failure(&data[..8], "", false)
            .unwrap_err()
    );
    assert_eq!(budget.report().total.live, 0);

    let compact = Program::parse(&format!("{source} → compact")).unwrap();
    let error = compact.run_f32_budgeted(&data, "", &budget).unwrap_err();
    assert_eq!(error.class, FailureClass::ResourceLimit);
    assert_eq!(error.counts.unwrap().observed, 4104);
    assert_eq!(budget.report().total.peak, 4096);
    assert_eq!(budget.report().total.live, 0);

    let budget = Budget::new(4104);
    assert_eq!(
        compact.run_f32_budgeted(&data, "", &budget),
        view.run_f32_budgeted(&data, "", &budget)
    );
    assert_eq!(budget.report().total.peak, 4104);
    assert_eq!(budget.report().total.live, 0);
}

#[test]
fn budgeted_views_keep_second_argument_failure_at_input_admission() {
    let program = Program::parse(
        "f : Vec F32 2 × Vec F32 2 → Vec F32 1
f(x,y) ← (x + y) → sliceAxis 0 0 1",
    )
    .unwrap();
    let data = [1., 2., f32::NAN, 4.];
    let budget = Budget::new(32);
    let failure = program.run_f32_budgeted(&data, "", &budget).unwrap_err();
    assert_eq!(
        failure,
        program.run_f32_with_failure(&data, "", false).unwrap_err()
    );
    assert_eq!(failure.class, FailureClass::Precondition);
    assert_eq!(failure.operation.as_deref(), Some("input"));
    assert_eq!(budget.report().total.live, 0);
}

#[test]
fn typed_call_guards_run_before_body_allocations_and_at_the_final_boundary() {
    let input_guard = "f : Vec F32 n → Vec F32 3
pin : Vec F32 3 → Vec F32 3
pin(x) ← x → abs
f(x) ← pin(x)";
    let final_input_guard = input_guard.replace("x → abs", "x");
    let final_result_guard = "f : Vec F32 n → Matrix F32 2 3
pack : Vec F32 k → Matrix F32 2 3
pack(x) ← x → reshape [2,_]
f(x) ← pack(x)";
    for (source, bad, good, peak) in [
        (input_guard, &[1., 2.][..], &[-1., 2., 3.][..], 24),
        (&final_input_guard, &[1., 2.], &[-1., 2., 3.], 12),
        (
            final_result_guard,
            &[1., 2., 3., 4.],
            &[1., 2., 3., 4., 5., 6.],
            24,
        ),
    ] {
        let program = Program::parse(source).unwrap();
        let input_bytes = std::mem::size_of_val(bad);
        let budget = Budget::new(input_bytes);
        let error = program.run_f32_budgeted(bad, "", &budget).unwrap_err();
        assert_eq!(error.operation.as_deref(), Some("array_call_shape"));
        assert!(error.message.contains("3 conflicts with 2"), "{error}");
        assert_eq!(
            error,
            program.run_f32_with_failure(bad, "", false).unwrap_err()
        );
        assert_eq!(budget.report().host.peak, input_bytes);
        assert_eq!(budget.report().total.live, 0);

        let budget = Budget::new(peak);
        assert_eq!(
            program.run_f32_budgeted(good, "", &budget),
            program.run_f32_with_failure(good, "", false)
        );
        assert_eq!(budget.report().host.peak, peak);
        assert_eq!(budget.report().total.live, 0);
    }
}

#[test]
fn budgeted_reshape_resolves_call_local_axes_from_runtime_slots() {
    let source = "f : Vec F32 n → Matrix F32 _ 2
pack : Matrix F32 2 k × Vec F32 m → Matrix F32 k 2
pack(witness, data) ← data → reshape [k,2]
f(x) ← pack(x → reshape [2,_], x)";
    let good = [1., 2., 3., 4., 5., 6.];
    let program = Program::parse(source).unwrap();
    let budget = Budget::new(24);
    let output = program.run_f32_budgeted(&good, "", &budget);
    assert_eq!(output.as_deref(), Ok("⟨result: [[1, 2], [3, 4], [5, 6]]⟩"));
    assert_eq!(output, program.run_f32_with_failure(&good, "", false));
    assert_eq!(budget.report().host.peak, 24);
    assert_eq!(budget.report().total.live, 0);

    // The first reshape still succeeds, but this helper asks for twice as
    // many elements as it receives. The local k must be resolved before the
    // budgeted path can diagnose that mismatch.
    let program = Program::parse(
        &source
            .replace("[k,2]", "[k,4]")
            .replace("Matrix F32 k 2", "Matrix F32 k 4")
            .replace("Matrix F32 _ 2", "Matrix F32 _ 4"),
    )
    .unwrap();
    let error = program.run_f32_budgeted(&good, "", &budget).unwrap_err();
    assert!(
        error.message.contains("reshape changes element count"),
        "{error}"
    );
    assert_eq!(
        error,
        program.run_f32_with_failure(&good, "", false).unwrap_err()
    );
    assert_eq!(budget.report().total.live, 0);
}
