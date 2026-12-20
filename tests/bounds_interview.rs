use std::collections::BTreeMap;
use tessera::bounds::{BoundsPlan, Choice, Difference, Slot::*};

fn binary(n: usize, edges: &[(usize, usize)]) -> BoundsPlan {
    let mut rules: Vec<_> = (0..n)
        .map(|i| Difference {
            from: Input(0),
            to: Output(i),
            min: 0,
            max: 1,
        })
        .collect();
    rules.extend(edges.iter().map(|&(a, b)| Difference {
        from: Output(a),
        to: Output(b),
        min: 0,
        max: 1,
    }));
    BoundsPlan::compile(1, n, &rules).unwrap()
}

#[test]
fn redundant_link_does_not_couple_two_windows() {
    let rules = [
        Difference {
            from: Input(0),
            to: Output(0),
            min: 0,
            max: 2,
        },
        Difference {
            from: Input(0),
            to: Output(1),
            min: 0,
            max: 2,
        },
        Difference {
            from: Output(0),
            to: Output(1),
            min: -2,
            max: 2,
        },
    ];
    let p = BoundsPlan::compile(1, 2, &rules).unwrap();
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let plan = set.interview(0).unwrap();
    assert_eq!(plan.blocks.len(), 2);
    assert_eq!(plan.bounds(), (2, 2));
}

#[test]
fn ordered_bits_need_a_middle_question() {
    let p = binary(3, &[(0, 1), (1, 2)]);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    assert_eq!(set.question(), Some(Choice::Output(0)));
    assert_eq!(set.interview(0).unwrap().bounds(), (2, 3));
    let plan = set.interview(10).unwrap();
    assert_eq!(plan.bounds(), (2, 2));
    assert_eq!(plan.next_question(), Some(Choice::Output(1)));
    for bit in 0..=1 {
        let next = set
            .select(Choice::Output(1), bit)
            .unwrap()
            .interview(0)
            .unwrap();
        assert_eq!(next.bounds(), (1, 1));
        assert_eq!(
            next.next_question(),
            Some(Choice::Output(if bit == 0 { 2 } else { 0 }))
        );
    }
}

// Independent exhaustive decision-tree oracle over explicit rows.
fn depth(rows: &[usize], n: usize, cache: &mut BTreeMap<Vec<usize>, usize>) -> usize {
    if rows.len() < 2 {
        return 0;
    }
    if let Some(&d) = cache.get(rows) {
        return d;
    }
    let mut best = n;
    for i in 0..n {
        let (a, b): (Vec<_>, Vec<_>) = rows.iter().copied().partition(|r| r >> i & 1 == 0);
        if a.is_empty() || b.is_empty() {
            continue;
        }
        best = best.min(1 + depth(&a, n, cache).max(depth(&b, n, cache)));
    }
    cache.insert(rows.to_vec(), best);
    best
}

#[test]
fn all_forward_relations_on_four_bits() {
    let pairs = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
    for mask in 0..64 {
        let edges: Vec<_> = pairs
            .iter()
            .enumerate()
            .filter(|(j, _)| mask >> j & 1 == 1)
            .map(|(_, e)| *e)
            .collect();
        let rows: Vec<usize> = (0usize..16)
            .filter(|r| edges.iter().all(|&(i, j)| r >> i & 1 <= r >> j & 1))
            .collect();
        let exact = depth(&rows, 4, &mut BTreeMap::new());
        let p = binary(4, &edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        for budget in [0, 1, 2, 3, 5, 8, 1000] {
            let plan = set.interview(budget).unwrap();
            let (lo, hi) = plan.bounds();
            assert!(lo <= exact && exact <= hi, "{edges:?} {plan:?} {exact}");
            assert!(plan.branches_examined <= budget);
            if budget == 1000 {
                assert_eq!(lo, hi);
            }
            let Some(Choice::Output(i)) = plan.next_question() else {
                panic!()
            };
            for bit in 0..=1 {
                let branch: Vec<_> = rows.iter().copied().filter(|r| r >> i & 1 == bit).collect();
                assert!(depth(&branch, 4, &mut BTreeMap::new()) < hi);
            }
        }
    }
}

#[test]
fn large_forced_offsets_are_one_decision() {
    let n = 100_000;
    let rules: Vec<_> = (1..n)
        .map(|i| Difference {
            from: Output(i - 1),
            to: Output(i),
            min: 1,
            max: 1,
        })
        .collect();
    let p = BoundsPlan::compile(0, n, &rules).unwrap();
    let set = p
        .weighted_repair(&[], &[])
        .unwrap()
        .optima(&p, &[], &[])
        .unwrap()
        .unwrap();
    let plan = set.interview(0).unwrap();
    assert_eq!(plan.bounds(), (1, 1));
    assert_eq!(plan.blocks[0].choices.len(), n);
}
