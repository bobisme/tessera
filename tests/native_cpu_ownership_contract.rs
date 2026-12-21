//! Production Rust ownership examples for bn-1wtf.
use tessera::{
    FailureClass,
    composite::Program,
    memory::Budget,
    modules::{EffectBindings, EffectGrants, Project, Timestamp, VirtualClock, VirtualProvider},
};

#[test]
fn overlapping_output_views_escape_and_compact_severs_the_owner() {
    let outputs = {
        let program = Program::parse(
            "f : Matrix Int 2 3 → ⟨left: Matrix Int 2 2 ∥ right: Matrix Int 2 2 ∥ packed: Matrix Int 2 2⟩
f(x) ←
  left ← x → sliceAxis 1 0 2
  right ← x → sliceAxis 1 1 3
  ⟨left: left ∥ right: right ∥ packed: right → compact⟩",
        )
        .unwrap();
        let input = vec![10, 20, 30, 40, 50, 60];
        program.int_output_views(&input, "").unwrap()
    };
    let [left, right, packed] = outputs.as_slice() else {
        panic!("expected three output views");
    };
    assert!(left.view.shares_storage(&right.view));
    assert_eq!(left.view.get(1), right.view.get(0));
    assert_eq!(left.view.get(3), right.view.get(2));
    assert_eq!(right.view.strides(), [3, 1]);
    assert_eq!(right.view.as_slice(), None);
    assert!(!packed.view.shares_storage(&right.view));
    assert_eq!(packed.view.backing(), [20, 30, 50, 60]);
    assert_eq!(packed.view.strides(), [2, 1]);
}

#[test]
fn deferred_stream_and_parked_child_keep_the_captured_values() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    std::fs::write(
        &source,
        r#"use std.task as task
make(xs) ← streamFrom([0, 1]) → mapStream(i ↦ Ok(xs[i]))
child(xs, unit) ←
  _ ← task.yield()
  map(x ↦ x + 1, xs)
run(xs, unit) ←
  ticket ← task.spawn(child(xs), [])
  _ ← task.yield()
  task.join(ticket)
main(xs) : Seq Int → (Result (Seq Int) IOError, Option (Seq Int)) ←
  (takeUpTo(2, make(xs)), task.scope(run(xs)))
"#,
    )
    .unwrap();
    let linked = Project::load(source).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default();
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    assert_eq!(
        plan.run_entry("[[4, 7, 9]]", false, &mut bindings)
            .unwrap()
            .0,
        "⟨result: (Ok([4, 7]), Some([5, 8, 10]))⟩"
    );
}

#[test]
fn checked_failure_releases_private_output_even_with_live_input_aliases() {
    let program = Program::parse(
        "f : Vec Int 3 → ⟨prefix: Vec Int 2 ∥ result: Vec Int 3⟩
f(x) ←
  prefix ← x → sliceAxis 0 0 2
  ⟨prefix: prefix ∥ result: x → abs⟩",
    )
    .unwrap();
    let input = [-3, i64::MIN, -5];
    let budget = Budget::new(48).with_reuse();
    let failure = program.run_int_budgeted(&input, "", &budget).unwrap_err();
    assert_eq!(failure.class, FailureClass::Arithmetic);
    assert!(failure.message.contains("logical index 1"));
    assert_eq!(input, [-3, i64::MIN, -5]);
    assert_eq!(budget.report().reuse.shared_or_pending, 1);
    assert_eq!(budget.report().host.live, 0);
    assert_eq!(
        program
            .run_int_budgeted(&[-3, -4, -5], "", &budget)
            .unwrap(),
        "⟨prefix: [-3, -4], result: [3, 4, 5]⟩"
    );
    assert_eq!(budget.report().host.live, 0);
}
