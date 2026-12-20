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
