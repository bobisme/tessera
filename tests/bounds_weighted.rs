use tessera::bounds::{
    Allowance, Answer, BoundsPlan, Difference,
    Limit::{self, *},
    Slot::{self, *},
    WeightedRepair,
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}
fn allow(side: Limit, unit_cost: u32, max_change: u64) -> Allowance {
    Allowance {
        side,
        unit_cost,
        max_change,
    }
}

fn schedule() -> (BoundsPlan, [Allowance; 4]) {
    let p = BoundsPlan::compile(
        1,
        2,
        &[
            rule(Input(0), Output(0), 5, 20),
            rule(Input(0), Output(0), 0, 2),
            rule(Input(0), Output(1), 9, 20),
            rule(Input(0), Output(1), 0, 6),
            rule(Output(0), Output(1), 4, 4),
        ],
    )
    .unwrap();
    (
        p,
        [
            allow(Minimum(0), 1, 3),
            allow(Maximum(1), 4, 2),
            allow(Minimum(2), 5, 3),
            allow(Maximum(3), 1, 3),
        ],
    )
}

#[test]
fn shared_constraint_couples_independent_conflicts() {
    let (p, mut policy) = schedule();
    let x = [0];
    let conflict = p.explain(&x).unwrap().unwrap();
    assert!(conflict.repairs(&p, &x).unwrap().next().is_none());
    let result = p.weighted_repair(&x, &policy).unwrap();
    result.verify(&p, &x, &policy).unwrap();
    let WeightedRepair::Optimal {
        changes,
        witness,
        cost,
        ..
    } = &result
    else {
        panic!()
    };
    assert_eq!(changes, &[1, 2, 1, 2]);
    assert_eq!(witness, &[4, 8]);
    assert_eq!(*cost, 16);
    assert_eq!(p.run(&x).unwrap(), Answer::Impossible);
    // Raising the price of the first deadline favors earlier appointments.
    policy[1].unit_cost = 8;
    let WeightedRepair::Optimal {
        changes,
        cost,
        witness,
        ..
    } = p.weighted_repair(&x, &policy).unwrap()
    else {
        panic!()
    };
    assert_eq!(cost, 18);
    assert_eq!(changes, [3, 0, 3, 0]);
    assert_eq!(witness, [2, 6]);
    assert!(result.verify(&p, &x, &policy).is_err());
    // Insufficient budget on the second appointment.
    policy[2].max_change = 0;
    let blocked = p.weighted_repair(&x, &policy).unwrap();
    assert!(matches!(blocked, WeightedRepair::Blocked(_)));
    blocked.verify(&p, &x, &policy).unwrap();
    assert!(blocked.verify(&p, &x, &schedule().1).is_err());
}

#[test]
fn equal_prices_allow_several_optimal_schedules() {
    use tessera::bounds::Choice::*;
    let (p, mut policy) = schedule();
    policy[1].unit_cost = 5;
    // Moving both appointments one minute later costs 5+1 and saves 1+5.
    let result = p.weighted_repair(&[0], &policy).unwrap();
    let set = result.optima(&p, &[0], &policy).unwrap().unwrap();
    assert_eq!(set.question(), Some(Change(0)));
    let interview = set.interview(0).unwrap();
    assert_eq!(interview.bounds(), (1, 1));
    assert_eq!(interview.blocks[0].choices.len(), 6);
    assert_eq!(interview.blocks[0].spanning, [Change(0)]);
    assert_eq!(set.range(Change(0)).unwrap(), 1..=3);
    assert_eq!(set.range(Change(1)).unwrap(), 0..=2);
    assert_eq!(set.range(Output(1)).unwrap(), 6..=8);
    for i in 1..=3 {
        let branch = set.select(Change(0), i).unwrap();
        assert_eq!(branch.question(), None);
        assert_eq!(branch.range(Change(1)).unwrap(), 3 - i..=3 - i);
        assert!(branch.select(Change(1), i).is_err());
        branch.example().verify(&p, &[0], &policy).unwrap();
    }
    assert!(set.select(Change(0), 0).is_err());
    assert!(set.select(Output(0), i128::MAX).is_err());
    assert!(set.range(Change(4)).is_err());
    assert_eq!(set.changes_for(&[3, 7]), Some(vec![2, 1, 2, 1]));
    assert_eq!(set.changes_for(&[3, 8]), None);
    result.verify(&p, &[0], &policy).unwrap();
    let WeightedRepair::Optimal { witness, cost, .. } = result else {
        panic!()
    };
    assert_eq!(cost, 18);
    assert!((2..=4).contains(&witness[0]));
    assert_eq!(witness[1], witness[0] + 4);
}

#[test]
fn compare_with_exhaustive_assignments_on_bounded_triangles() {
    use tessera::bounds::Choice::*;
    // Hard windows make this enumeration complete. For a fixed assignment
    // each positive price forces the smallest necessary change per side.
    let bands = [(-3, -1), (0, 2), (1, 1), (2, -1)];
    let endpoints = [(0, 1), (1, 2), (2, 0), (0, 2)];
    let mut counts = [0; 3];
    for mut code in 0..4usize.pow(4) {
        let mut rules: Vec<_> = (0..3)
            .map(|i| rule(Input(0), Slot::Output(i), -2, 2))
            .collect();
        for (a, b) in endpoints {
            let (lo, hi) = bands[code % 4];
            code /= 4;
            rules.push(rule(Slot::Output(a), Slot::Output(b), lo, hi));
        }
        let p = BoundsPlan::compile(1, 3, &rules).unwrap();
        for prices in [[1, 1, 1, 1], [1, 3, 5, 2], [5, 2, 1, 4]] {
            let policy = [
                allow(Minimum(3), prices[0], 3),
                allow(Maximum(4), prices[1], 3),
                allow(Minimum(5), prices[2], 2),
                allow(Maximum(5), prices[3], 2),
                allow(Maximum(6), 2, 3),
            ];
            let mut best = None;
            let mut cases = vec![];
            for a in -2..=2 {
                for b in -2..=2 {
                    for c in -2..=2 {
                        let y = [a, b, c];
                        let mut cost = 0u128;
                        let mut edits = vec![0u64; policy.len()];
                        let mut ok = true;
                        for (i, (u, v)) in endpoints.iter().copied().enumerate() {
                            let r = rules[i + 3];
                            let diff = y[v] - y[u];
                            for (side, need) in [
                                (Minimum(i + 3), r.min - diff),
                                (Maximum(i + 3), diff - r.max),
                            ] {
                                if need <= 0 {
                                    continue;
                                }
                                if let Some(w) = policy
                                    .iter()
                                    .find(|w| w.side == side && w.max_change >= need as u64)
                                {
                                    cost += u128::from(w.unit_cost) * need as u128;
                                    edits[policy.iter().position(|a| a.side == side).unwrap()] =
                                        need as u64;
                                } else {
                                    ok = false;
                                }
                            }
                        }
                        if ok {
                            best = Some(cost.min(best.unwrap_or(u128::MAX)));
                        }
                        cases.push((y, edits, ok.then_some(cost)));
                    }
                }
            }
            let result = p.weighted_repair(&[0], &policy).unwrap();
            result.verify(&p, &[0], &policy).unwrap();
            let set = result.optima(&p, &[0], &policy).unwrap();
            assert_eq!(set.is_some(), best.is_some());
            if let Some(set) = set {
                let mut winners = vec![];
                for (y, edits, cost) in cases {
                    assert_eq!(set.changes_for(&y), (cost == best).then(|| edits.clone()));
                    if cost == best {
                        winners.push((y, edits));
                    }
                }
                assert_eq!(set.question().is_none(), winners.len() == 1);
                let interview = set.interview(1000).unwrap();
                let fixed: Vec<_> = interview.blocks.iter().flat_map(|b| &b.spanning).collect();
                let distinct: std::collections::BTreeSet<Vec<_>> = winners
                    .iter()
                    .map(|(y, e)| {
                        fixed
                            .iter()
                            .map(|&&c| match c {
                                Output(i) => i128::from(y[i]),
                                Change(j) => i128::from(e[j]),
                            })
                            .collect()
                    })
                    .collect();
                assert_eq!(distinct.len(), winners.len());
                for block in &interview.blocks {
                    for (left, _) in &winners {
                        for (right, _) in &winners {
                            let mixed = std::array::from_fn::<_, 3, _>(|i| {
                                if block.choices.contains(&Output(i)) {
                                    left[i]
                                } else {
                                    right[i]
                                }
                            });
                            assert!(set.changes_for(&mixed).is_some());
                        }
                    }
                }
                for choice in (0..3).map(Output).chain((0..policy.len()).map(Change)) {
                    let values: std::collections::BTreeSet<_> = winners
                        .iter()
                        .map(|(y, e)| match choice {
                            Output(i) => i128::from(y[i]),
                            Change(i) => i128::from(e[i]),
                        })
                        .collect();
                    assert_eq!(
                        set.range(choice).unwrap().collect::<Vec<_>>(),
                        values.iter().copied().collect::<Vec<_>>()
                    );
                    for v in values {
                        let branch = set.select(choice, v).unwrap();
                        assert_eq!(branch.range(choice).unwrap(), v..=v);
                        for (y, e) in &winners {
                            let selected = match choice {
                                Output(i) => i128::from(y[i]),
                                Change(i) => i128::from(e[i]),
                            };
                            assert_eq!(branch.changes_for(y).is_some(), selected == v);
                        }
                    }
                }
            }
            let actual = match result {
                WeightedRepair::Blocked(_) => None,
                WeightedRepair::Optimal { cost, .. } => Some(cost),
            };
            assert_eq!(actual, best, "{rules:?} {policy:?}");
            counts[match best {
                None => 0,
                Some(0) => 1,
                _ => 2,
            }] += 1;
        }
    }
    assert!(counts.iter().all(|&n| n > 0));
}

#[test]
fn independent_ties_stay_compact() {
    use tessera::bounds::Choice;
    // 2^128 optimal edit vectors. Each question fixes one pair of edits.
    let mut rules = vec![];
    let mut policy = vec![];
    for i in 0..128 {
        rules.push(rule(Input(0), Output(i), 1, 1));
        rules.push(rule(Input(0), Output(i), 0, 0));
        policy.push(allow(Minimum(2 * i), 1, 1));
        policy.push(allow(Maximum(2 * i + 1), 1, 1));
    }
    let plan = BoundsPlan::compile(1, 128, &rules).unwrap();
    let set = plan
        .weighted_repair(&[0], &policy)
        .unwrap()
        .optima(&plan, &[0], &policy)
        .unwrap()
        .unwrap();
    assert_eq!(set.question(), Some(Choice::Change(0)));
    let interview = set.interview(0).unwrap();
    assert_eq!(interview.blocks.len(), 128);
    assert_eq!(interview.bounds(), (128, 128));
    assert_eq!(interview.branches_examined, 0);
    assert!(interview.blocks.iter().all(|b| b.choices.len() == 3));
    let branch = set.select(Choice::Change(0), 1).unwrap();
    assert_eq!(branch.range(Choice::Change(1)).unwrap(), 0..=0);
    assert_eq!(branch.question(), Some(Choice::Change(2)));
    assert!(branch.changes_for(&[0; 128]).is_some());
    assert!(branch.changes_for(&[1; 128]).is_none());
    assert!(set.changes_for(&[1; 128]).is_some());
}

#[test]
fn free_outputs_and_full_width_amounts() {
    use tessera::bounds::Choice::*;
    let p = BoundsPlan::compile(2, 2, &[rule(Input(0), Input(1), i64::MIN, i64::MIN)]).unwrap();
    let policy = [allow(Maximum(0), 1, u64::MAX)];
    let x = [0, i64::MAX];
    let r = p.weighted_repair(&x, &policy).unwrap();
    let set = r.optima(&p, &x, &policy).unwrap().unwrap();
    let max = i128::from(u64::MAX);
    assert_eq!(set.range(Change(0)).unwrap(), max..=max);
    assert_eq!(set.question(), Some(Output(0)));
    let set = set.select(Output(0), i128::from(i64::MIN)).unwrap();
    assert_eq!(set.question(), Some(Output(1)));
    let set = set.select(Output(1), i128::from(i64::MAX)).unwrap();
    assert_eq!(set.question(), None);
    assert_eq!(set.changes_for(&[i64::MIN, i64::MAX]), Some(vec![u64::MAX]));
}

#[test]
fn extreme_values_protection_and_policy_errors() {
    let p = BoundsPlan::compile(2, 1, &[rule(Input(0), Input(1), i64::MIN, i64::MIN)]).unwrap();
    let a = allow(Maximum(0), u32::MAX, u64::MAX);
    let x = [0, i64::MAX];
    let WeightedRepair::Optimal { changes, cost, .. } = p.weighted_repair(&x, &[a]).unwrap() else {
        panic!()
    };
    assert_eq!(changes, [u64::MAX]);
    assert_eq!(cost, u128::from(u64::MAX) * u128::from(u32::MAX));
    assert!(matches!(
        p.weighted_repair(&x, &[]).unwrap(),
        WeightedRepair::Blocked(_)
    ));
    assert!(matches!(
        p.weighted_repair(&[0, i64::MIN], &[]).unwrap(),
        WeightedRepair::Optimal { cost: 0, .. }
    ));
    for policy in [
        vec![a, a],
        vec![allow(Minimum(0), 1, 1)],
        vec![allow(Maximum(0), 0, 2)],
        vec![allow(I64Min(0), 1, 1)],
        vec![allow(Maximum(1), 1, 2)],
    ] {
        assert!(p.weighted_repair(&x, &policy).is_err());
    }
    assert!(p.weighted_repair(&[], &[a]).is_err());
    let p = BoundsPlan::compile(1, 1, &[rule(Input(0), Output(0), 1, 2)]).unwrap();
    let WeightedRepair::Optimal { cost, witness, .. } = p
        .weighted_repair(&[i64::MAX], &[allow(Minimum(0), 2, 1)])
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(cost, 2);
    assert_eq!(witness, [i64::MAX]);
}

#[test]
fn reject_tampering_and_feasible_but_costlier_proposals() {
    let (p, policy) = schedule();
    let result = p.weighted_repair(&[0], &policy).unwrap();
    for i in 0..5 {
        let mut bad = result.clone();
        let WeightedRepair::Optimal {
            cost,
            witness,
            changes,
            flow,
        } = &mut bad
        else {
            panic!()
        };
        match i {
            0 => *cost -= 1,
            1 => flow.fill(0),
            2 => witness.clear(),
            3 => {
                *witness = vec![2, 6];
                *changes = vec![3, 0, 3, 0];
                *cost = 18;
            }
            _ => flow[0] = u128::MAX,
        }
        assert!(bad.verify(&p, &[0], &policy).is_err());
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_checks_joint_optimum_and_blocked_policy() {
    let dir = tempfile::tempdir().unwrap();
    let check = |text: String, expected: bool| {
        let path = dir.path().join("Weighted.lean");
        std::fs::write(&path, text).unwrap();
        let out = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.success(), expected, "{log}");
        if !expected {
            assert!(log.contains("omega could not prove"), "{log}");
        }
    };
    let (p, mut policy) = schedule();
    let proof = p
        .weighted_repair(&[0], &policy)
        .unwrap()
        .lean(&p, &[0], &policy)
        .unwrap();
    check(proof.replace("16 ≤", "17 ≤"), false);
    check(proof, true);
    policy[1].unit_cost = 5;
    let tied = p
        .weighted_repair(&[0], &policy)
        .unwrap()
        .optima(&p, &[0], &policy)
        .unwrap()
        .unwrap();
    check(tied.lean().unwrap(), true);
    let fixed = tied.interview(0).unwrap().blocks.remove(0).spanning;
    check(tied.lean_questions(&fixed).unwrap(), true);
    check(tied.lean_questions(&[]).unwrap(), false);
    let restricted = tied
        .select(tessera::bounds::Choice::Change(0), 2)
        .unwrap()
        .lean()
        .unwrap();
    check(
        restricted.replace("∧ d0 = 2 := by", "∧ d0 = 3 := by"),
        false,
    );
    check(restricted, true);
    policy[2].max_change = 0;
    check(
        p.weighted_repair(&[0], &policy)
            .unwrap()
            .lean(&p, &[0], &policy)
            .unwrap(),
        true,
    );
    let free = BoundsPlan::compile(0, 1, &[]).unwrap();
    check(
        free.weighted_repair(&[], &[])
            .unwrap()
            .lean(&free, &[], &[])
            .unwrap(),
        true,
    );
}
