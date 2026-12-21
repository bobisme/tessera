use std::collections::BTreeMap;

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_checks_cut_search_and_capacity() {
    let result = std::process::Command::new("lean")
        .args(["-DwarningAsError=true", "verification/QuestionBook.lean"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success() && !log.contains("sorryAx"), "{log}");
}
use tessera::bounds::{BoundsPlan, Choice, Difference, QuestionBook, Slot::*};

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
    let book = trained(3);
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
        let learned = book.plan(&set, 0).unwrap();
        let (lo, hi) = learned.interview.bounds();
        assert!(lo <= exact && exact <= hi);
        if let Some(Choice::Output(i)) = learned.interview.next_question() {
            for bit in 0..=1 {
                let branch: Vec<_> = rows.iter().copied().filter(|r| r >> i & 1 == bit).collect();
                assert!(depth(&branch, 4, &mut BTreeMap::new()) < hi);
            }
        }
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

fn trained(n: usize) -> QuestionBook {
    let p = binary(n, &(1..n).map(|i| (i - 1, i)).collect::<Vec<_>>());
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let mut book = QuestionBook::default();
    book.learn(&set, 0).unwrap();
    assert!(book.splits().is_empty());
    let search = book.learn(&set, 128).unwrap();
    assert!(search.branches_examined > 0);
    assert_eq!(search.bounds().0, search.bounds().1);
    book.learn(&set, 128).unwrap();
    assert_eq!(book.splits().len(), 1);
    book
}

fn fork_book() -> QuestionBook {
    let p = binary(3, &[(0, 1), (0, 2)]);
    let source = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let mut book = QuestionBook::default();
    book.learn(&source, 0).unwrap();
    assert!(book.roles().is_empty());
    let plan = book.learn(&source, 64).unwrap();
    assert_eq!(plan.bounds(), (3, 3));
    assert_eq!(book.roles(), [(0, 2)]);
    book
}

#[test]
fn transfer_to_reversed_fork_and_follow_every_answer() {
    let book = fork_book();
    // Three arms of length three, joined at their upper end. Repeated
    // and transitive links must not change the learned role.
    let mut edges = vec![];
    for start in [0, 3, 6] {
        edges.extend([
            (start, start + 1),
            (start + 1, start + 2),
            (start + 2, 9),
            (start, 9),
            (start, 9),
        ]);
    }
    let p = binary(10, &edges);
    let set = p
        .weighted_repair(&[-5], &[])
        .unwrap()
        .optima(&p, &[-5], &[])
        .unwrap()
        .unwrap();
    let learned = book.plan(&set, 0).unwrap();
    let proof = learned.separators[0].as_ref().unwrap();
    assert_eq!(proof.counts, [1, 64]);
    assert_eq!(proof.remaining, [0, 6]);
    assert_eq!(learned.interview.bounds(), (7, 7));
    assert_eq!(learned.interview.next_question(), Some(Choice::Output(9)));
    assert_eq!(learned.pivots_checked, 1);
    let balanced = QuestionBook::balanced().plan(&set, 0).unwrap();
    assert_eq!(balanced.separators, [None]);
    let all = QuestionBook::all_separators().plan(&set, 0).unwrap();
    assert_eq!(all.interview.bounds(), (7, 7));
    assert!(all.pivots_checked > learned.pivots_checked);
    let mut counts = [0; 2];
    let mut worst = 0;
    for row in 0usize..1024 {
        let y: Vec<_> = (0..10).map(|i| -5 + ((row >> i) & 1) as i64).collect();
        if set.changes_for(&y).is_none() {
            continue;
        }
        counts[row >> 9] += 1;
        let mut branch = set.clone();
        let mut used = 0;
        loop {
            let next = book.plan(&branch, 0).unwrap();
            assert_eq!(next.interview.branches_examined, 0);
            let Some(Choice::Output(i)) = next.interview.next_question() else {
                break;
            };
            branch = branch.select(Choice::Output(i), y[i].into()).unwrap();
            used += 1;
            assert!(used <= 7);
        }
        assert!(branch.question().is_none());
        worst = worst.max(used);
    }
    assert_eq!(counts, proof.counts);
    assert_eq!(worst, proof.depth());
}

#[test]
fn learned_fork_role_misses_diamond_middle() {
    let p = binary(4, &[(0, 1), (0, 2), (1, 3), (2, 3)]);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let mut book = fork_book();
    let miss = book.plan(&set, 0).unwrap();
    assert_eq!(miss.separators, [None]);
    assert_eq!(miss.interview.bounds(), (3, 4));
    for control in [QuestionBook::balanced(), QuestionBook::all_separators()] {
        let hit = control.plan(&set, 0).unwrap();
        assert_eq!(hit.interview.bounds(), (3, 3));
        assert_eq!(hit.separators[0].as_ref().unwrap().counts, [3, 3]);
    }
    // Exact search can teach a second role without discarding the first.
    book.learn(&set, 128).unwrap();
    assert_eq!(book.roles(), [(0, 2), (1, 1)]);
    assert_eq!(book.plan(&set, 0).unwrap().interview.bounds(), (3, 3));
}

#[test]
fn reject_product_with_unmatched_information_bound() {
    // Two arms each with three positions: 1 + 3*3 = 10 schedules.
    // Root first costs five questions; counting proves only four.
    let p = binary(5, &[(0, 1), (1, 2), (0, 3), (3, 4)]);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let result = fork_book().plan(&set, 0).unwrap();
    assert_eq!(result.rejected, 1);
    assert_eq!(result.separators, [None]);
    assert_eq!(
        result.interview.bounds(),
        set.interview(0).unwrap().bounds()
    );
}

#[test]
fn generate_counterexamples_from_one_fork() {
    use tessera::bounds::CutFormula;
    let p = binary(3, &[(0, 1), (0, 2)]);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let mut training = vec![
        QuestionBook::default()
            .recursive(&set, 0, 100)
            .unwrap()
            .unwrap(),
    ];
    assert!(CutFormula::challenge(&[], 8, 0).unwrap().is_none());
    assert!(CutFormula::challenge(&[&training[0]], 65, 100).is_err());
    assert!(
        CutFormula::challenge(&[&training[0]], 8, 0)
            .unwrap_err()
            .contains("budget")
    );
    for (a, b) in [(2, 1), (3, 2), (1, 2)] {
        let examples = training.iter().collect::<Vec<_>>();
        let n = a + 1 + b;
        assert!(
            CutFormula::challenge(&examples, n - 1, 1000)
                .unwrap()
                .is_none()
        );
        let test = CutFormula::challenge(&examples, 8, 1000).unwrap().unwrap();
        assert_eq!((test.below, test.above), (a, b));
        let rows: Vec<_> = (0usize..1 << n)
            .filter(|r| {
                (0..a).all(|i| r >> i & 1 <= r >> a & 1)
                    && (a + 1..n).all(|j| r >> a & 1 <= r >> j & 1)
            })
            .collect();
        let exact = depth(&rows, n, &mut BTreeMap::new());
        assert_eq!(test.tree.schedules(), rows.len() as u128);
        assert_eq!(test.tree.depth(), exact);
        assert_eq!(test.previous.flips(&test.tree), Some(exact - 1));
        assert_eq!(test.revised.flips(&test.tree), Some(exact));
        assert!(examples.iter().all(|t| test.revised.explains(t)));
        training.push(test.tree);
    }
    let examples = training.iter().collect::<Vec<_>>();
    assert_eq!(
        CutFormula::conjecture(&examples),
        Some(CutFormula {
            a: 1,
            b: -1,
            threshold: 0
        })
    );
    assert!(CutFormula::challenge(&examples, 64, 0).unwrap().is_none());
}

#[test]
#[ignore = "requires Lean 4.36"]
fn conjectured_boundary_is_checked_on_new_orders() {
    use tessera::bounds::CutFormula;
    let solve = |n, edges: &[(usize, usize)]| {
        let p = binary(n, edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        QuestionBook::default()
            .recursive(&set, 0, 1000)
            .unwrap()
            .unwrap()
    };
    let fork = solve(3, &[(0, 1), (0, 2)]);
    let left = solve(4, &[(0, 2), (1, 2), (2, 3)]);
    let right = solve(4, &[(0, 1), (1, 2), (1, 3)]);
    let wider = solve(6, &[(0, 3), (1, 3), (2, 3), (3, 4), (3, 5)]);
    let examples = [&fork, &left, &right, &wider];
    let mut book = QuestionBook::default();
    assert!(CutFormula::conjecture(&[]).is_none());
    let early = CutFormula::conjecture(&examples[..3]).unwrap();
    assert!(!early.explains(&wider));
    assert!(book.promote(early, &examples).is_err());
    // Fits the fork, but fails monotonicity when predecessor counts grow.
    let bad = CutFormula {
        a: -1,
        b: -1,
        threshold: -1,
    };
    assert!(bad.explains(&fork));
    assert!(
        book.promote(bad, &[&fork])
            .unwrap_err()
            .contains("Lean did not certify")
    );
    assert!(book.formulas().is_empty());
    book.promote(early, &examples[..3]).unwrap();
    assert!(early.certify_centers().is_err());
    let f = CutFormula::conjecture(&examples).unwrap();
    f.certify_centers().unwrap();
    book.promote(f, &examples).unwrap();
    book.promote(f, &examples).unwrap();
    assert_eq!(book.formulas(), [early, f]);
    let pairs: Vec<_> = (0..5)
        .flat_map(|i| (i + 1..5).map(move |j| (i, j)))
        .collect();
    let mut cache = BTreeMap::new();
    let mut improved = false;
    for mask in 0..1024 {
        let edges: Vec<_> = pairs
            .iter()
            .enumerate()
            .filter(|(k, _)| mask >> k & 1 == 1)
            .map(|(_, e)| *e)
            .collect();
        let p = binary(5, &edges);
        let set = p
            .weighted_repair(&[-5], &[])
            .unwrap()
            .optima(&p, &[-5], &[])
            .unwrap()
            .unwrap();
        let rows: Vec<_> = (0usize..32)
            .filter(|r| edges.iter().all(|&(i, j)| r >> i & 1 <= r >> j & 1))
            .collect();
        let exact = depth(&rows, 5, &mut cache);
        let r = book.plan(&set, 0).unwrap();
        let (lo, hi) = r.interview.bounds();
        assert!(lo <= exact && exact <= hi);
        let Some(Choice::Output(i)) = r.interview.next_question() else {
            panic!()
        };
        for bit in 0..=1 {
            let part: Vec<_> = rows.iter().copied().filter(|r| r >> i & 1 == bit).collect();
            assert!(depth(&part, 5, &mut cache) < hi);
        }
        for proof in r.boundaries.iter().flatten() {
            improved = true;
            let mut y = [-5; 5];
            for &(i, v) in &proof.schedule {
                y[i] = v;
            }
            assert!(set.changes_for(&y).is_some());
            for &i in &proof.necessary {
                let mut alt = y;
                alt[i] = -9 - y[i];
                assert!(set.changes_for(&alt).is_some());
            }
        }
    }
    assert!(improved);
}

#[test]
fn five_bit_branching_bounds_match_explicit_decision_trees() {
    let pairs: Vec<_> = (0..5)
        .flat_map(|a| (a + 1..5).map(move |b| (a, b)))
        .collect();
    let books = [
        fork_book(),
        QuestionBook::balanced(),
        QuestionBook::all_separators(),
    ];
    let mut cache = BTreeMap::new();
    let mut hits = [0; 3];
    for mask in 0..1024 {
        let edges: Vec<_> = pairs
            .iter()
            .enumerate()
            .filter(|(j, _)| mask >> j & 1 == 1)
            .map(|(_, e)| *e)
            .collect();
        let rows: Vec<usize> = (0usize..32)
            .filter(|r| edges.iter().all(|&(i, j)| r >> i & 1 <= r >> j & 1))
            .collect();
        let exact = depth(&rows, 5, &mut cache);
        let p = binary(5, &edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let mut count = 1;
        let mut total = 0;
        for block in 0..set.interview(0).unwrap().blocks.len() {
            let tree = books[0].recursive(&set, block, 1000).unwrap().unwrap();
            let internal = books[0].internal(&set, block, 1000).unwrap().unwrap();
            internal.verify(&set, block).unwrap();
            assert_eq!(internal.depth(), tree.depth());
            let mut paths = std::collections::BTreeSet::new();
            for row in &rows {
                let mut answers = vec![];
                while let Some((i, v)) = internal.next(&answers).unwrap() {
                    answers.push(v[(row >> i) & 1]);
                    assert!(answers.len() <= internal.depth());
                }
                paths.insert(answers);
            }
            assert_eq!(paths.len() as u128, tree.schedules());
            let mid = books[0].middle_first(&set, block).unwrap();
            let mut height = [1; 5];
            for i in 0..5 {
                for &(a, b) in &edges {
                    if a == i {
                        height[b] = height[b].max(height[a] + 1);
                    }
                }
            }
            if height.iter().all(|&h| h <= 3) {
                assert!(mid.is_some());
            }
            if let Some(plan) = mid {
                plan.verify(&set, block).unwrap();
                assert_eq!(plan.depth(), tree.depth());
                let mut paths = std::collections::BTreeSet::new();
                for row in &rows {
                    let mut answers = vec![];
                    while let Some((i, v)) = plan.next(&answers).unwrap() {
                        answers.push(v[(row >> i) & 1]);
                        assert!(answers.len() <= plan.depth());
                    }
                    paths.insert(answers);
                }
                assert_eq!(paths.len() as u128, tree.schedules());
            }
            if let Some(plan) = books[0].anchored(&set, block).unwrap() {
                plan.verify(&set, block).unwrap();
                assert_eq!(plan.depth(), tree.depth());
                let mut paths = std::collections::BTreeSet::new();
                for row in &rows {
                    let mut answers = vec![];
                    while let Some((i, v)) = plan.next(&answers).unwrap() {
                        answers.push(v[(row >> i) & 1]);
                        assert!(answers.len() <= plan.depth());
                    }
                    paths.insert(answers);
                }
                assert_eq!(paths.len() as u128, tree.schedules());
            }
            let compact = QuestionBook::default()
                .with_conditional_bounds()
                .recursive(&set, block, 1000)
                .unwrap()
                .unwrap();
            compact.verify(&set, block).unwrap();
            assert_eq!(
                (compact.schedules(), compact.depth()),
                (tree.schedules(), tree.depth())
            );
            tree.verify(&set, block).unwrap();
            count *= tree.schedules();
            total += tree.depth();
            for strategy in [&tree, &compact] {
                let mut transcripts = std::collections::BTreeSet::new();
                for row in &rows {
                    let mut answers = vec![];
                    while let Some((i, values)) = strategy.next(&answers).unwrap() {
                        assert_eq!(values, [0, 1]);
                        answers.push(((row >> i) & 1) as i64);
                        assert!(answers.len() <= tree.depth());
                    }
                    transcripts.insert(answers);
                }
                assert_eq!(transcripts.len() as u128, tree.schedules());
            }
        }
        assert_eq!(count, rows.len() as u128);
        assert_eq!(total, exact, "{edges:?}");
        for (j, book) in books.iter().enumerate() {
            let r = book.plan(&set, 0).unwrap();
            let (lo, hi) = r.interview.bounds();
            assert!(lo <= exact && exact <= hi, "{edges:?} {r:?}");
            if r.separators.iter().any(Option::is_some) {
                hits[j] += 1;
            }
            let Some(Choice::Output(i)) = r.interview.next_question() else {
                panic!()
            };
            for bit in 0..=1 {
                let branch: Vec<_> = rows.iter().copied().filter(|r| r >> i & 1 == bit).collect();
                assert!(depth(&branch, 5, &mut cache) < hi);
            }
        }
    }
    assert!(hits.iter().all(|&n| n > 0));
    assert!(hits[2] >= hits[0] && hits[2] >= hits[1]);
}

#[test]
fn independent_residuals_consume_only_their_own_answers() {
    let book = QuestionBook::default();
    for (k, slot) in [(2, 1), (3, 1), (2, 3), (3, 3)] {
        let n = 4 * k + 1;
        let low = |i: usize| 17 * i as i64 - 90;
        let mut rules: Vec<_> = (0..n)
            .map(|i| Difference {
                from: Input(0),
                to: Output(i),
                min: low(i),
                max: low(i) + 1,
            })
            .collect();
        let mut edges = vec![];
        // Interleave the four-reading chains in the output numbering.
        for i in 1..=k {
            edges.extend([
                (0, i + slot * k),
                (i, i + k),
                (i + k, i + 2 * k),
                (i + 2 * k, i + 3 * k),
            ]);
        }
        for &(i, j) in &edges {
            let min = low(j) - low(i);
            rules.push(Difference {
                from: Output(i),
                to: Output(j),
                min,
                max: min + 1,
            });
        }
        let p = BoundsPlan::compile(1, n, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let plan = book.factored(&set, 0, 1000).unwrap().unwrap();
        plan.verify(&set, 0).unwrap();
        assert!(plan.products() > 0 && plan.reused() > 0);
        assert!(book.factored(&set, 0, plan.states() - 1).unwrap().is_none());
        let joint = book.internal(&set, 0, 1000).unwrap().unwrap();
        let expected = if slot == 3 { &plan } else { &joint };
        let limit = expected.states();
        let auto = book.automatic(&set, 0, limit).unwrap().unwrap();
        auto.verify(&set, 0).unwrap();
        assert_eq!(
            (auto.depth(), auto.states(), auto.products()),
            (plan.depth(), limit, expected.products())
        );
        assert!(book.automatic(&set, 0, limit - 1).unwrap().is_none());
        let rows: Vec<_> = (0..1usize << n)
            .filter(|x| edges.iter().all(|&(i, j)| x >> i & 1 <= x >> j & 1))
            .collect();
        if k == 2 {
            assert_eq!(plan.depth(), depth(&rows, n, &mut BTreeMap::new()));
        }
        let mut traces = std::collections::BTreeSet::new();
        let mut lengths = std::collections::BTreeSet::new();
        for row in rows {
            let mut answers = vec![];
            let mut asked = std::collections::BTreeSet::new();
            while let Some((i, v)) = plan.next(&answers).unwrap() {
                assert!(asked.insert(i));
                assert_eq!(v, [low(i), low(i) + 1]);
                answers.push(v[(row >> i) & 1]);
            }
            lengths.insert(answers.len());
            assert!(traces.insert(answers.clone()));
            answers.push(0);
            assert!(plan.next(&answers).is_err());
        }
        assert!(lengths.len() > 1);
        assert_eq!(lengths.last(), Some(&plan.depth()));
        assert_eq!(plan.depth(), 3 * k + usize::from(slot == 3));
    }
}

#[test]
fn transport_replays_overlapping_and_dual_orders() {
    let book = QuestionBook::default();
    for n in [11, 31] {
        let low = |i: usize| i as i64 * 13 - 100;
        let mut rules: Vec<_> = (0..n)
            .map(|i| Difference {
                from: Input(0),
                to: Output(i),
                min: low(i),
                max: low(i) + 1,
            })
            .collect();
        // In the first graph, the initial question leaves mirror-image
        // forks. The second graph has many overlapping chain intervals.
        let edges: Vec<_> = if n == 11 {
            [(0, 1), (1, 2), (2, 3), (3, 4), (3, 5)]
                .into_iter()
                .flat_map(|(a, b)| [(a, b), (b + 5, if a == 0 { 0 } else { a + 5 })])
                .collect()
        } else {
            (1..n).map(|i| (i - 1, i)).collect()
        };
        for &(i, j) in &edges {
            let min = low(j) - low(i);
            rules.push(Difference {
                from: Output(i),
                to: Output(j),
                min,
                max: min + 1,
            });
        }
        let p = BoundsPlan::compile(1, n, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let budget = if n == 11 { 100 } else { n - 1 };
        let plan = book.internal(&set, 0, budget).unwrap().unwrap();
        plan.verify(&set, 0).unwrap();
        assert!(plan.reused() > 0);
        assert!(book.internal(&set, 0, plan.states() - 1).unwrap().is_none());
        let rows: Vec<_> = if n == 11 {
            (0..1usize << n)
                .filter(|x| edges.iter().all(|&(i, j)| x >> i & 1 <= x >> j & 1))
                .collect()
        } else {
            assert_eq!((plan.states(), plan.depth()), (30, 5));
            (0..=n).map(|cut| (1usize << n) - (1usize << cut)).collect()
        };
        let mut transcripts = std::collections::BTreeSet::new();
        let mut worst = 0;
        for row in rows {
            let mut answers = vec![];
            let mut asked = std::collections::BTreeSet::new();
            while let Some((i, v)) = plan.next(&answers).unwrap() {
                assert!(asked.insert(i));
                assert_eq!(v, [low(i), low(i) + 1]);
                let mut invalid = answers.clone();
                invalid.push(low(i) - 1);
                assert!(plan.next(&invalid).is_err());
                answers.push(v[(row >> i) & 1]);
            }
            worst = worst.max(answers.len());
            assert!(transcripts.insert(answers));
        }
        assert_eq!(worst, plan.depth());
    }
}

#[test]
fn reversal_exchanges_answer_costs_but_keeps_coordinate_windows() {
    let book = QuestionBook::default();
    // 2,3,4 -> 1 -> 0 -> remaining outputs. The upper pivot has
    // the smaller index, so an unsound merge can pick a worse question.
    for n in [6, 8] {
        let edges: Vec<(usize, usize)> = (2..5)
            .map(|i| (i, 1))
            .chain([(1, 0)])
            .chain((5..n).map(|i| (0, i)))
            .collect();
        let rows: Vec<_> = (0..1usize << n)
            .filter(|x| edges.iter().all(|&(i, j)| x >> i & 1 <= x >> j & 1))
            .collect();
        let costs = |pivot: usize| {
            [0usize, 1].map(|bit| {
                let part: Vec<_> = rows
                    .iter()
                    .copied()
                    .filter(|x| x >> pivot & 1 == bit)
                    .collect();
                depth(&part, n, &mut BTreeMap::new())
            })
        };
        let low = |i: usize| 7 * i as i64 - 19;
        let mut rules: Vec<_> = (0..n)
            .map(|i| Difference {
                from: Input(0),
                to: Output(i),
                min: low(i),
                max: low(i) + 1,
            })
            .collect();
        for (i, j) in edges {
            let min = low(j) - low(i);
            rules.push(Difference {
                from: Output(i),
                to: Output(j),
                min,
                max: min + 1,
            });
        }
        let p = BoundsPlan::compile(1, n, &rules).unwrap();
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let plan = book.internal(&set, 0, 5).unwrap().unwrap();
        plan.verify(&set, 0).unwrap();
        if n == 8 {
            assert_eq!((costs(0), costs(1)), ([3, 4], [4, 3]));
            assert_eq!(plan.pivot_groups(), [vec![0, 1]]);
            assert_eq!((plan.states(), plan.depth()), (3, 5));
        } else {
            assert_eq!((costs(0), costs(1)), ([1, 4], [2, 3]));
            assert_eq!(plan.pivot_groups(), [vec![0], vec![1]]);
            assert_eq!((plan.states(), plan.depth()), (5, 4));
            assert_eq!(plan.next(&[]).unwrap().unwrap().0, 1);
        }
        let mut transcripts = std::collections::BTreeSet::new();
        for row in rows {
            let mut answers = vec![];
            while let Some((i, v)) = plan.next(&answers).unwrap() {
                assert_eq!(v, [low(i), low(i) + 1]);
                answers.push(v[(row >> i) & 1]);
            }
            assert!(answers.len() <= plan.depth() && transcripts.insert(answers));
        }
    }
}

#[test]
fn unequal_rings_cannot_share_pivots() {
    // Both rings have the same endpoints and identical degree profiles.
    // A permutation fixing the endpoints must preserve each ring size.
    let mut edges = vec![];
    for (start, k) in [(1, 3), (7, 4)] {
        for i in 0..k {
            let a = start + i;
            let b = a + k;
            edges.extend([(0, a), (a, b), (a, start + k + (i + 1) % k), (b, 15)]);
        }
    }
    let p = binary(16, &edges);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let book = QuestionBook::default();
    assert!(book.internal(&set, 0, 4).unwrap().is_none());
    let plan = book.internal(&set, 0, 5).unwrap().unwrap();
    plan.verify(&set, 0).unwrap();
    assert_eq!(
        plan.pivot_groups(),
        [vec![1, 2, 3, 4, 5, 6], vec![7, 8, 9, 10, 11, 12, 13, 14]]
    );
    assert_eq!(plan.depth(), 14);
}

#[test]
fn cycle_symmetry_collapses_ring_pivots() {
    let book = QuestionBook::default();
    for k in [3, 4, 5, 8, 63, 64] {
        let n = 2 * k + 2;
        let edges: Vec<_> = (0..k)
            .flat_map(|i| {
                [
                    (0, i + 1),
                    (i + 1, k + i + 1),
                    (i + 1, k + 1 + (i + 1) % k),
                    (k + i + 1, n - 1),
                ]
            })
            .collect();
        let p = binary(n, &edges);
        let set = p
            .weighted_repair(&[-2], &[])
            .unwrap()
            .optima(&p, &[-2], &[])
            .unwrap()
            .unwrap();
        let plan = book
            .internal(&set, 0, 3)
            .unwrap()
            .unwrap_or_else(|| panic!("width {k}"));
        plan.verify(&set, 0).unwrap();
        assert_eq!(plan.pivot_groups(), vec![(1..=2 * k).collect::<Vec<_>>()]);
        assert_eq!((plan.states(), plan.depth()), (3, 2 * k));
        assert!(book.internal(&set, 0, 2).unwrap().is_none());
        if k <= 4 {
            let rows: Vec<_> = (0..1usize << n)
                .filter(|x| edges.iter().all(|&(i, j)| x >> i & 1 <= x >> j & 1))
                .collect();
            assert_eq!(depth(&rows, n, &mut BTreeMap::new()), plan.depth());
            let mut paths = std::collections::BTreeSet::new();
            for row in rows {
                let mut answers = vec![];
                while let Some((i, v)) = plan.next(&answers).unwrap() {
                    answers.push(v[(row >> i) & 1]);
                }
                assert!(answers.len() <= plan.depth() && paths.insert(answers));
            }
        }
    }
}

#[test]
fn repeated_branches_are_not_twins() {
    let book = QuestionBook::default();
    for k in [2, 3, 8, 64] {
        let n = 2 * k + 2;
        // Reverse the numbering of the private leaves.
        let edges: Vec<_> = (0..k)
            .flat_map(|i| [(k - 1 - i, k + i), (k + i, 2 * k)])
            .chain([(2 * k, 2 * k + 1)])
            .collect();
        let p = binary(n, &edges);
        let set = p
            .weighted_repair(&[-6], &[])
            .unwrap()
            .optima(&p, &[-6], &[])
            .unwrap()
            .unwrap();
        let bound = 3 * k;
        let plan = book.internal(&set, 0, bound).unwrap().unwrap();
        plan.verify(&set, 0).unwrap();
        assert_eq!(
            plan.pivot_groups(),
            vec![(k..2 * k).collect::<Vec<_>>(), vec![2 * k]]
        );
        assert_eq!((plan.states(), plan.depth()), (bound, 2 * k));
        assert_eq!(plan.reused(), 1);
        assert!(book.internal(&set, 0, bound - 1).unwrap().is_none());
        if k <= 3 {
            let rows: Vec<_> = (0..1usize << n)
                .filter(|x| edges.iter().all(|&(i, j)| x >> i & 1 <= x >> j & 1))
                .collect();
            assert_eq!(depth(&rows, n, &mut BTreeMap::new()), plan.depth());
            let mut paths = std::collections::BTreeSet::new();
            for row in rows {
                let mut answers = vec![];
                while let Some((i, v)) = plan.next(&answers).unwrap() {
                    answers.push(v[(row >> i) & 1]);
                }
                assert!(answers.len() <= plan.depth() && paths.insert(answers));
            }
        }
    }
}

#[test]
fn twins_keep_distinct_answers_and_offsets() {
    let book = QuestionBook::default();
    for k in [2, 4, 5000] {
        // Complete layers of widths 1,k,1,1. The k twins can disagree.
        let n = k + 3;
        let mut rules: Vec<_> = (0..n)
            .map(|i| Difference {
                from: Input(0),
                to: Output(i),
                min: i as i64,
                max: i as i64 + 1,
            })
            .collect();
        for (i, j) in (1..=k)
            .flat_map(|i| [(0, i), (i, k + 1)])
            .chain([(k + 1, k + 2), (0, 1)])
        {
            let min = (j - i) as i64;
            rules.push(Difference {
                from: Output(i),
                to: Output(j),
                min,
                max: min + 1,
            });
        }
        let p = BoundsPlan::compile(1, n, &rules).unwrap();
        let set = p
            .weighted_repair(&[-8], &[])
            .unwrap()
            .optima(&p, &[-8], &[])
            .unwrap()
            .unwrap();
        assert!(book.internal(&set, 0, 4).unwrap().is_none());
        let plan = book.internal(&set, 0, 5).unwrap().unwrap();
        plan.verify(&set, 0).unwrap();
        assert_eq!(
            plan.pivot_groups(),
            vec![(1..=k).collect::<Vec<_>>(), vec![k + 1]]
        );
        assert_eq!((plan.states(), plan.depth()), (5, k + 1));
        assert_eq!(
            book.by_width(&set, 0).unwrap().unwrap().depth(),
            plan.depth()
        );
        if k <= 4 {
            let mut paths = std::collections::BTreeSet::new();
            for mask in 0..1usize << k {
                let mut answers = vec![];
                while let Some((i, v)) = plan.next(&answers).unwrap() {
                    assert_eq!(v, [i as i64 - 8, i as i64 - 7]);
                    let bit = if i == 0 {
                        0
                    } else if i > k {
                        1
                    } else {
                        mask >> (i - 1) & 1
                    };
                    answers.push(v[bit]);
                }
                assert!(paths.insert(answers));
            }
        }
    }
}

#[test]
fn internal_core_budget_and_matching_leaves() {
    let book = QuestionBook::default();
    for k in [1, 4, 5000] {
        let mut edges = vec![(k, k + 1)];
        for i in 0..k {
            edges.push((i, k));
            edges.push((k + 1, k + 2 + i));
        }
        let p = binary(2 * k + 2, &edges);
        let set = p
            .weighted_repair(&[-3], &[])
            .unwrap()
            .optima(&p, &[-3], &[])
            .unwrap()
            .unwrap();
        assert!(book.internal(&set, 0, 2).unwrap().is_none());
        let plan = book.internal(&set, 0, 3).unwrap().unwrap();
        plan.verify(&set, 0).unwrap();
        assert_eq!(plan.states(), 3);
        assert_eq!(plan.depth(), k + 2);
        assert!(plan.next(&[0]).is_err());
        assert!(plan.next(&vec![-3; 2 * k + 2]).is_err());
        assert_eq!(plan.next(&[]).unwrap(), Some((k, [-3, -2])));
        let other = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        assert!(plan.verify(&other, 0).is_err());
    }
}

#[test]
fn middle_matching_reroutes_and_scales() {
    let book = QuestionBook::default();
    // Greedy pairs 0 with 4. Reroute it to 5 so 1 can use 4.
    let p = binary(6, &[(0, 2), (1, 2), (2, 4), (0, 3), (3, 5), (1, 5)]);
    let set = p
        .weighted_repair(&[-2], &[])
        .unwrap()
        .optima(&p, &[-2], &[])
        .unwrap()
        .unwrap();
    let plan = book.middle_first(&set, 0).unwrap().unwrap();
    assert_eq!(plan.paths().collect::<Vec<_>>(), [[0, 3, 5], [1, 2, 4]]);
    assert_eq!(plan.depth(), 4);
    assert!(plan.next(&[0]).is_err());
    assert!(plan.next(&[-2; 5]).is_err());
    let chain = binary(4, &[(0, 1), (1, 2), (2, 3)]);
    let other = chain
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&chain, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(book.middle_first(&other, 0).unwrap().is_none());
    assert!(plan.verify(&other, 0).is_err());

    // One middle represents 25 million possible endpoint pairs.
    let k = 5000;
    let edges: Vec<_> = (0..k).flat_map(|i| [(i, k), (k, k + 1 + i)]).collect();
    let p = binary(2 * k + 1, &edges);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let plan = book.middle_first(&set, 0).unwrap().unwrap();
    plan.verify(&set, 0).unwrap();
    assert_eq!(plan.depth(), k + 1);
    assert_eq!(plan.next(&[]).unwrap(), Some((k, [0, 1])));
    assert_eq!(plan.next(&[0]).unwrap(), Some((k + 1, [0, 1])));
    assert_eq!(plan.next(&[1]).unwrap(), Some((0, [0, 1])));
}

#[test]
fn moving_one_anchor_raises_the_optimum() {
    let book = QuestionBook::default();
    for center in [3, 5] {
        let edges = [
            (0, 3),
            (0, 4),
            (0, 5),
            (1, 3),
            (2, 3),
            (3, 6),
            (4, 6),
            (5, 6),
            (center, 7),
            (center, 8),
        ];
        let p = binary(9, &edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let rows: Vec<_> = (0usize..512)
            .filter(|r| edges.iter().all(|&(i, j)| r >> i & 1 <= r >> j & 1))
            .collect();
        let exact = depth(&rows, 9, &mut BTreeMap::new());
        let mid = book.middle_first(&set, 0).unwrap().unwrap();
        mid.verify(&set, 0).unwrap();
        assert_eq!(mid.depth(), exact);
        let mut witness = [0; 9];
        for (i, v) in mid.witness() {
            witness[i] = v;
        }
        assert!(set.changes_for(&witness).is_some());
        let mut trace = vec![];
        while let Some((i, _)) = mid.next(&trace).unwrap() {
            let mut neighbor = witness;
            neighbor[i] ^= 1;
            assert!(set.changes_for(&neighbor).is_some());
            trace.push(witness[i]);
        }
        assert_eq!(trace.len(), exact);
        let fast = book.anchored(&set, 0).unwrap();
        if center == 3 {
            let plan = fast.unwrap();
            assert_eq!((rows.len(), exact, plan.depth()), (40, 6, 6));
            let mut traces = std::collections::BTreeSet::new();
            for row in rows {
                let mut answers = vec![];
                while let Some((i, v)) = plan.next(&answers).unwrap() {
                    answers.push(v[(row >> i) & 1]);
                }
                assert!(answers.len() <= exact);
                assert!(traces.insert(answers));
            }
        } else {
            assert!(fast.is_none());
            assert_eq!(exact, 7);
            let witness = [0, 0, 0, 1, 1, 0, 1, 1, 1];
            assert!(set.changes_for(&witness).is_some());
            for i in [1, 2, 3, 4, 5, 7, 8] {
                let mut neighbor = witness;
                neighbor[i] ^= 1;
                assert!(set.changes_for(&neighbor).is_some());
            }
        }
    }
}

#[test]
fn anchors_must_cover_both_sides() {
    let book = QuestionBook::default();
    // Every adjacent pair has representatives, but the middle layer
    // needs different ones for the two interfaces.
    let edges = [
        (0, 2),
        (0, 3),
        (1, 2),
        (2, 4),
        (3, 4),
        (3, 5),
        (0, 2),
        (0, 5),
    ];
    let p = binary(6, &edges);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(book.anchored(&set, 0).unwrap().is_none());
    let mut valid = edges.to_vec();
    valid.push((2, 5));
    let p = binary(6, &valid);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let plan = book.anchored(&set, 0).unwrap().unwrap();
    assert!(book.by_width(&set, 0).unwrap().is_none());
    assert_eq!(plan.depth(), 4);
}

#[test]
fn missing_comparisons_change_the_followups() {
    let book = QuestionBook::default();
    let edges = [(0, 3), (0, 4), (0, 5), (1, 3), (2, 3)];
    let p = binary(6, &edges);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let plan = book.anchored(&set, 0).unwrap().unwrap();
    let mut extra = edges.to_vec();
    extra.push((1, 4));
    let other = binary(6, &extra);
    let changed = other
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&other, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(plan.verify(&changed, 0).is_err());
    let revised = book.anchored(&changed, 0).unwrap().unwrap();
    for (strategy, s, target) in [(&plan, &set, 6), (&revised, &changed, 5)] {
        let y = [0, 1, 0, 1, 1, 0];
        let mut answers = vec![];
        let mut remaining = s.clone();
        while let Some((i, v)) = strategy.next(&answers).unwrap() {
            assert_eq!(v, [0, 1]);
            for bit in v {
                assert!(remaining.select(Choice::Output(i), bit.into()).is_ok());
            }
            answers.push(y[i]);
            remaining = remaining.select(Choice::Output(i), y[i].into()).unwrap();
        }
        assert!(remaining.question().is_none());
        assert_eq!(answers.len(), target);
    }
}

#[test]
fn sparse_anchors_beyond_word_size() {
    let mut edges = vec![];
    let width = 32;
    let layers = 128;
    for k in 1..layers {
        let a = k * width - 1;
        let b = a + width;
        for j in 0..width {
            edges.push((a - j, b));
            edges.push((a, b - j));
        }
    }
    let p = binary(width * layers, &edges);
    let set = p
        .weighted_repair(&[-1], &[])
        .unwrap()
        .optima(&p, &[-1], &[])
        .unwrap()
        .unwrap();
    let book = QuestionBook::default();
    let plan = book.anchored(&set, 0).unwrap().unwrap();
    plan.verify(&set, 0).unwrap();
    assert_eq!(plan.depth(), 70);
    assert!(book.by_width(&set, 0).unwrap().is_none());
    let mut answers = vec![];
    while let Some((i, v)) = plan.next(&answers).unwrap() {
        assert_eq!(v, [-1, 0]);
        answers.push(v[usize::from(i >= width)]);
    }
    assert!(answers.len() <= plan.depth());
}

#[test]
fn delayed_bounds_match_explicit_schedules() {
    fn oracle(
        rows: &[usize],
        n: usize,
        r: usize,
        cache: &mut BTreeMap<(Vec<usize>, usize), usize>,
    ) -> usize {
        if rows.len() == 1 {
            return 0;
        }
        let key = (rows.to_vec(), r);
        if let Some(&v) = cache.get(&key) {
            return v;
        }
        let v = if r == 0 {
            rows.iter()
                .map(|x| (0..n).filter(|i| rows.contains(&(x ^ (1 << i)))).count())
                .max()
                .unwrap()
        } else {
            (0..n)
                .filter_map(|i| {
                    let (a, b): (Vec<_>, Vec<_>) =
                        rows.iter().copied().partition(|x| x >> i & 1 == 0);
                    if a.is_empty() || b.is_empty() {
                        return None;
                    }
                    Some(1 + oracle(&a, n, r - 1, cache).max(oracle(&b, n, r - 1, cache)))
                })
                .min()
                .unwrap()
        };
        cache.insert(key, v);
        v
    }
    let book = QuestionBook::default();
    for n in 2..=8 {
        for cuts in 1usize..1 << (n - 1) {
            let level = |i: usize| (cuts & ((1 << i) - 1)).count_ones();
            let edges: Vec<_> = (0..n)
                .flat_map(|i| {
                    (i + 1..n)
                        .filter(move |&j| level(i) + 1 == level(j))
                        .map(move |j| (n - 1 - i, n - 1 - j))
                })
                .collect();
            let rows: Vec<_> = (0usize..1 << n)
                .filter(|x| edges.iter().all(|&(i, j)| x >> i & 1 <= x >> j & 1))
                .collect();
            let p = binary(n, &edges);
            let set = p
                .weighted_repair(&[-4], &[])
                .unwrap()
                .optima(&p, &[-4], &[])
                .unwrap()
                .unwrap();
            let plan = book.layered(&set, 0, 1000).unwrap().unwrap();
            let grouped = book.internal(&set, 0, 1000).unwrap().unwrap();
            grouped.verify(&set, 0).unwrap();
            assert_eq!(grouped.depth(), plan.depth());
            let inside = (level(n - 1) as usize).saturating_sub(1);
            let symmetric = (0..n).all(|i| level(i) + level(n - 1 - i) == level(n - 1));
            assert_eq!(
                grouped.pivot_groups().len(),
                if symmetric {
                    inside.div_ceil(2)
                } else {
                    inside
                }
            );
            let mut seen = std::collections::BTreeSet::new();
            for row in &rows {
                let mut answers = vec![];
                while let Some((i, v)) = grouped.next(&answers).unwrap() {
                    answers.push(v[(row >> i) & 1]);
                }
                assert!(answers.len() <= grouped.depth() && seen.insert(answers));
            }
            plan.verify(&set, 0).unwrap();
            let ordered = book.by_width(&set, 0).unwrap().unwrap();
            ordered.verify(&set, 0).unwrap();
            assert_eq!(ordered.depth(), plan.depth(), "{n} {cuts}");
            let mut transcripts = std::collections::BTreeSet::new();
            let mut longest = 0;
            for x in &rows {
                let mut answers = vec![];
                while let Some((i, v)) = ordered.next(&answers).unwrap() {
                    assert_eq!(v, [-4, -3]);
                    answers.push(v[(x >> i) & 1]);
                }
                longest = longest.max(answers.len());
                assert!(transcripts.insert(answers));
            }
            assert_eq!(longest, ordered.depth());
            let mut widths = vec![0; level(n - 1) as usize + 1];
            for i in 0..n {
                widths[level(i) as usize] += 1;
            }
            let fast = book.alternating(&set, 0).unwrap();
            assert_eq!(fast.is_some(), widths.windows(3).all(|w| w[0] == w[2]));
            if let Some(fast) = fast {
                fast.verify(&set, 0).unwrap();
                assert_eq!((fast.rounds(), fast.depth()), (plan.rounds(), plan.depth()));
                let mut paths = std::collections::BTreeSet::new();
                let mut worst = 0;
                for x in &rows {
                    let mut answers = vec![];
                    while let Some((i, v)) = fast.next(&answers).unwrap() {
                        assert_eq!(v, [-4, -3]);
                        answers.push(v[(x >> i) & 1]);
                    }
                    worst = worst.max(answers.len());
                    assert!(paths.insert(answers));
                }
                assert_eq!(worst, fast.depth());
            }
            let mut cache = BTreeMap::new();
            for (r, &d) in plan.bounds_by_round().iter().enumerate() {
                assert_eq!(d, oracle(&rows, n, r, &mut cache));
                if r < plan.rounds() {
                    assert!(d < plan.depth());
                }
            }
            let mut paths = std::collections::BTreeSet::new();
            let mut worst = 0;
            for x in &rows {
                let mut answers = vec![];
                while let Some((i, v)) = plan.next(&answers).unwrap() {
                    assert_eq!(v, [-4, -3]);
                    answers.push(v[(x >> i) & 1]);
                }
                worst = worst.max(answers.len());
                assert!(paths.insert(answers));
            }
            assert_eq!(worst, plan.depth());
            if n <= 6 {
                assert_eq!(depth(&rows, n, &mut BTreeMap::new()), plan.depth());
            }
        }
    }
}

#[test]
fn width_tree_matches_all_interval_splits() {
    let mut seed = 19u32;
    for n in 2..=33 {
        let mut widths = vec![];
        let mut edges = vec![];
        let (mut start, mut end) = (0, 0);
        for _ in 0..n {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let w = 1 + (seed >> 28) as usize;
            widths.push(w);
            for i in start..end {
                for j in end..end + w {
                    edges.push((i, j));
                }
            }
            (start, end) = (end, end + w);
        }
        let p = binary(end, &edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let plan = QuestionBook::default().by_width(&set, 0).unwrap().unwrap();
        let mut dp = vec![vec![0; n + 1]; n + 1];
        for i in 0..=n {
            dp[i][i] = widths[i.saturating_sub(1)..(i + 1).min(n)]
                .iter()
                .map(|w| w - 1)
                .sum::<usize>();
        }
        for size in 1..=n {
            for i in 0..=n - size {
                let j = i + size;
                dp[i][j] = 1 + (i..j).map(|k| dp[i][k].max(dp[k + 1][j])).min().unwrap();
            }
        }
        assert_eq!(plan.depth(), dp[0][n], "{widths:?}");
    }
}

#[test]
fn arbitrary_width_costs_exceed_machine_word() {
    let mut edges = vec![];
    let mut n = 0;
    let mut start = 0;
    for width in [128, 128, 1, 1, 1, 1, 1, 1] {
        for i in start..n {
            for j in n..n + width {
                edges.push((i, j));
            }
        }
        (start, n) = (n, n + width);
    }
    let p = binary(n, &edges);
    let set = p
        .weighted_repair(&[-7], &[])
        .unwrap()
        .optima(&p, &[-7], &[])
        .unwrap()
        .unwrap();
    let book = QuestionBook::default();
    assert!(book.alternating(&set, 0).unwrap().is_none());
    let ordered = book.by_width(&set, 0).unwrap().unwrap();
    ordered.verify(&set, 0).unwrap();
    assert_eq!(ordered.cut_costs(), [127, 254, 127, 0, 0, 0, 0, 0, 0]);
    assert_eq!(ordered.depth(), 256);
    assert!(ordered.next(&[0]).is_err());
    assert!(ordered.next(&[-7; 257]).is_err());
    let mut answers = vec![];
    let mut asked = std::collections::BTreeSet::new();
    while let Some((i, v)) = ordered.next(&answers).unwrap() {
        assert!(asked.insert(i));
        answers.push(v[usize::from(i >= 128)]);
    }
    assert_eq!(answers.len(), 256);
    let shifted = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(ordered.verify(&shifted, 0).is_err());
}

#[test]
fn alternating_large_orders_and_offset_windows() {
    for count in [7usize, 8, 9, 31, 32, 33, 4096] {
        let mut first = 0;
        let mut end = 0;
        let mut rules = vec![];
        for k in 0..count {
            let next = end + if k % 2 == 0 { 2 } else { 5 };
            for j in end..next {
                rules.push(Difference {
                    from: Input(0),
                    to: Output(j),
                    min: j as i64,
                    max: j as i64 + 1,
                });
                for i in first..end {
                    let offset = (j - i) as i64;
                    rules.push(Difference {
                        from: Output(i),
                        to: Output(j),
                        min: offset,
                        max: offset + 1,
                    });
                }
            }
            (first, end) = (end, next);
        }
        let p = BoundsPlan::compile(1, end, &rules).unwrap();
        let set = p
            .weighted_repair(&[-1], &[])
            .unwrap()
            .optima(&p, &[-1], &[])
            .unwrap()
            .unwrap();
        let book = QuestionBook::default();
        let plan = book.alternating(&set, 0).unwrap().unwrap();
        assert_eq!(plan.layer_count(), count);
        if end <= 64 {
            let exact = book.layered(&set, 0, 100_000).unwrap().unwrap();
            assert_eq!(
                (exact.depth(), exact.rounds()),
                (plan.depth(), plan.rounds())
            );
        } else {
            assert!(book.layered(&set, 0, 100_000).unwrap().is_none());
        }
        let mut answers = vec![];
        while let Some((i, v)) = plan.next(&answers).unwrap() {
            assert_eq!(v, [i as i64 - 1, i as i64]);
            answers.push(v[usize::from(i >= 2)]);
        }
        assert_eq!(answers.len(), plan.depth());
        if count == 4096 {
            assert_eq!((plan.depth(), plan.rounds()), (18, 11));
        }
    }
}

#[test]
fn alternating_rejects_missing_edges_even_with_duplicates() {
    let book = QuestionBook::default();
    let mut edges = vec![
        (0, 2),
        (0, 2),
        (1, 2),
        (1, 3),
        (0, 4),
        (1, 5),
        (2, 4),
        (2, 5),
        (3, 4),
        (3, 5),
    ];
    for complete in [false, true] {
        if complete {
            edges.push((0, 3));
        }
        let p = binary(6, &edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let fast = book.alternating(&set, 0).unwrap();
        assert_eq!(fast.is_some(), complete);
        assert_eq!(book.by_width(&set, 0).unwrap().is_some(), complete);
        if let Some(plan) = fast {
            assert_eq!(plan.depth(), 4);
            assert!(plan.next(&[2]).is_err());
            assert!(plan.next(&[0; 5]).is_err());
            let shifted = p
                .weighted_repair(&[1], &[])
                .unwrap()
                .optima(&p, &[1], &[])
                .unwrap()
                .unwrap();
            assert!(plan.verify(&shifted, 0).is_err());
        }
    }
}

#[test]
fn layered_budget_and_target_checks() {
    let book = QuestionBook::default();
    let p = binary(4, &[(0, 2), (1, 2), (1, 3)]);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(book.layered(&set, 0, 100).unwrap().is_none());
    let p = binary(4, &[(0, 1), (1, 2), (2, 3)]);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(book.layered(&set, 0, 0).unwrap().is_none());
    let plan = book.layered(&set, 0, 100).unwrap().unwrap();
    assert!(plan.next(&[2]).is_err());
    assert!(plan.next(&[0; 5]).is_err());
    let shifted = p
        .weighted_repair(&[1], &[])
        .unwrap()
        .optima(&p, &[1], &[])
        .unwrap()
        .unwrap();
    assert!(plan.verify(&shifted, 0).is_err());
}

#[test]
fn two_schedules_force_an_extra_question() {
    let book = QuestionBook::default().with_conditional_bounds();
    for k in 2..=16 {
        let n = 4 * k;
        let edges: Vec<_> = (0..3 * k)
            .flat_map(|i| ((i / k + 1) * k..(i / k + 2) * k).map(move |j| (n - 1 - i, n - 1 - j)))
            .collect();
        let p = binary(n, &edges);
        let input = [i64::MAX - 1];
        let set = p
            .weighted_repair(&input, &[])
            .unwrap()
            .optima(&p, &input, &[])
            .unwrap()
            .unwrap();
        assert!(book.recursive(&set, 0, 0).unwrap().is_none());
        let tree = book.recursive(&set, 0, 1).unwrap().unwrap();
        tree.verify(&set, 0).unwrap();
        assert_eq!(
            (tree.states(), tree.depth(), tree.schedules()),
            (3, 2 * k + 1, 4 * (1u128 << k) - 3)
        );
        let mut covered = vec![false; n];
        for witness in tree.conditional_schedules().unwrap() {
            let mut y = vec![0; n];
            for (i, v) in witness {
                y[i] = v;
            }
            assert!(set.changes_for(&y).is_some());
            let mut flips = 0;
            for i in 0..n {
                let mut alt = y.clone();
                alt[i] ^= 1;
                if set.changes_for(&alt).is_none() {
                    covered[i] = true;
                } else {
                    flips += 1;
                }
            }
            assert_eq!(flips, 2 * k);
        }
        assert!(covered.iter().all(|&v| v));
        if k <= 3 {
            let rows: Vec<_> = (0usize..1 << n)
                .filter(|r| edges.iter().all(|&(i, j)| r >> i & 1 <= r >> j & 1))
                .collect();
            assert_eq!(depth(&rows, n, &mut BTreeMap::new()), tree.depth());
            let mut traces = std::collections::BTreeSet::new();
            for r in rows {
                let mut answers = vec![];
                while let Some((i, v)) = tree.next(&answers).unwrap() {
                    answers.push(v[(r >> i) & 1]);
                }
                assert!(answers.len() <= tree.depth());
                assert!(traces.insert(answers));
            }
        }
    }
}

#[test]
fn all_lower_bits_precede_all_upper_bits() {
    let edges: Vec<_> = (0..3).flat_map(|i| (3..6).map(move |j| (i, j))).collect();
    let p = binary(6, &edges);
    let set = p
        .weighted_repair(&[-2], &[])
        .unwrap()
        .optima(&p, &[-2], &[])
        .unwrap()
        .unwrap();
    let book = QuestionBook::all_separators();
    assert_eq!(book.plan(&set, 0).unwrap().separators, [None]);
    assert!(book.recursive(&set, 0, 0).unwrap().is_none());
    assert!(book.recursive(&set, 1, 100).is_err());
    let tree = book.recursive(&set, 0, 1000).unwrap().unwrap();
    assert_eq!(tree.schedules(), 15);
    assert_eq!(tree.depth(), 6);
    assert!(tree.next(&[0]).is_err());
    assert!(tree.next(&[-2; 7]).is_err());
    let shifted = p
        .weighted_repair(&[1], &[])
        .unwrap()
        .optima(&p, &[1], &[])
        .unwrap()
        .unwrap();
    assert!(tree.verify(&shifted, 0).is_err());
    assert!(
        book.recursive(&set, 0, tree.pivots_checked() - 1)
            .unwrap()
            .is_none()
    );
    let mut worst = 0;
    for row in 0usize..64 {
        let y: Vec<_> = (0..6).map(|i| -2 + ((row >> i) & 1) as i64).collect();
        if set.changes_for(&y).is_none() {
            continue;
        }
        let mut branch = set.clone();
        let mut answers = vec![];
        while let Some((i, values)) = tree.next(&answers).unwrap() {
            assert_eq!(values, [-2, -1]);
            answers.push(y[i]);
            branch = branch.select(Choice::Output(i), y[i].into()).unwrap();
        }
        assert!(branch.question().is_none());
        worst = worst.max(answers.len());
    }
    assert_eq!(worst, tree.depth());
}

fn hard_book() -> QuestionBook {
    let edges: Vec<_> = (0..3).flat_map(|i| (3..6).map(move |j| (i, j))).collect();
    let p = binary(6, &edges);
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let mut book = QuestionBook::default();
    let tree = book.recursive(&set, 0, 1000).unwrap().unwrap();
    assert!(book.learn_hard_case(&tree));
    book
}

#[test]
fn sparse_witnesses_and_rejected_middle() {
    let book = hard_book();
    for mask in 0..64 {
        let pairs = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
        let edges: Vec<_> = pairs
            .iter()
            .enumerate()
            .filter(|(j, _)| mask >> j & 1 == 1)
            .map(|(_, e)| *e)
            .collect();
        let p = binary(4, &edges);
        let set = p
            .weighted_repair(&[7], &[])
            .unwrap()
            .optima(&p, &[7], &[])
            .unwrap()
            .unwrap();
        let replay = book.plan(&set, 0).unwrap();
        for (b, hard) in replay.interview.blocks.iter().zip(&replay.hard_cases) {
            if b.spanning.len() < 3 {
                continue;
            }
            let two_levels = !edges.iter().any(|&(i, j)| {
                b.choices.contains(&Choice::Output(i)) && edges.iter().any(|&(u, _)| u == j)
            });
            assert_eq!(hard.is_some(), two_levels);
            if let Some(w) = hard {
                assert_eq!(b.lower, b.upper);
                let mut y = [7; 4];
                for &(i, v) in w {
                    y[i] = v;
                }
                assert!(set.changes_for(&y).is_some());
                for &(i, v) in w {
                    y[i] = 15 - v;
                    assert!(set.changes_for(&y).is_some());
                    y[i] = v;
                }
            }
        }
    }
    let chain = binary(3, &[(0, 1), (1, 2)]);
    let set = chain
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&chain, &[0], &[])
        .unwrap()
        .unwrap();
    let mut cold = QuestionBook::default();
    assert!(!cold.learn_hard_case(&cold.recursive(&set, 0, 32).unwrap().unwrap()));
}

#[test]
fn sparse_depth_without_enumerating_or_counting_schedules() {
    let edges: Vec<_> = (0..9999)
        .map(|i| if i % 2 == 0 { (i, i + 1) } else { (i + 1, i) })
        .collect();
    let p = binary(10000, &edges);
    let set = p
        .weighted_repair(&[-2], &[])
        .unwrap()
        .optima(&p, &[-2], &[])
        .unwrap()
        .unwrap();
    let result = hard_book().plan(&set, 0).unwrap();
    assert_eq!(result.interview.bounds(), (10000, 10000));
    assert_eq!(result.interview.branches_examined, 0);
    assert_eq!(result.hard_cases[0].as_ref().unwrap().len(), 10000);
}

#[test]
fn complete_layers_compile_to_one_state() {
    let book = hard_book();
    for (a, b) in [(2, 4), (5, 3), (32, 32)] {
        let edges: Vec<_> = (0..a)
            .flat_map(|i| (a..a + b).map(move |j| (j, i)))
            .collect();
        let p = binary(a + b, &edges);
        let set = p
            .weighted_repair(&[0], &[])
            .unwrap()
            .optima(&p, &[0], &[])
            .unwrap()
            .unwrap();
        let tree = book.recursive(&set, 0, 0).unwrap().unwrap();
        assert_eq!(tree.schedules(), (1u128 << a) + (1u128 << b) - 1);
        assert_eq!(
            (tree.states(), tree.pivots_checked(), tree.depth()),
            (1, 0, a + b)
        );
        tree.verify(&set, 0).unwrap();
        let mut hard = vec![0; b];
        hard.extend(vec![1; a]);
        assert_eq!(tree.next(&hard).unwrap(), None);
        assert_eq!(tree.next(&vec![1; b]).unwrap(), None);
        assert!(tree.next(&[2]).is_err());
        if a + b <= 8 {
            let mut traces = std::collections::BTreeSet::new();
            for row in 0usize..1 << (a + b) {
                let y: Vec<_> = (0..a + b).map(|i| ((row >> i) & 1) as i64).collect();
                if set.changes_for(&y).is_none() {
                    continue;
                }
                let mut answers = vec![];
                while let Some((i, _)) = tree.next(&answers).unwrap() {
                    answers.push(y[i]);
                }
                assert!(traces.insert(answers));
            }
            assert_eq!(traces.len() as u128, tree.schedules());
        }
    }
    let sparse = binary(4, &[(0, 2), (0, 3), (1, 3)]);
    let set = sparse
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&sparse, &[0], &[])
        .unwrap()
        .unwrap();
    assert!(book.recursive(&set, 0, 0).unwrap().is_none());
    assert_eq!(book.plan(&set, 0).unwrap().interview.bounds(), (4, 4));
}

#[test]
fn sixty_four_bit_star_uses_independent_subtrees() {
    let p = binary(64, &(1..64).map(|i| (0, i)).collect::<Vec<_>>());
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let tree = fork_book().recursive(&set, 0, 64).unwrap().unwrap();
    assert_eq!(tree.schedules(), (1u128 << 63) + 1);
    assert_eq!(tree.depth(), 64);
    assert_eq!(tree.next(&[1]).unwrap(), None);
    assert_eq!(tree.next(&[0; 64]).unwrap(), None);
}

#[test]
fn replay_every_cut_in_shifted_reversed_chains() {
    let book = trained(3);
    assert_eq!(book.splits(), [(1, 2)]);
    for n in [5usize, 7, 14, 31, 64] {
        let p = binary(n, &(1..n).map(|i| (i, i - 1)).collect::<Vec<_>>());
        let set = p
            .weighted_repair(&[-7], &[])
            .unwrap()
            .optima(&p, &[-7], &[])
            .unwrap()
            .unwrap();
        let empty = QuestionBook::default().plan(&set, 0).unwrap();
        assert_eq!(empty.interview.bounds().1, n);
        let mut worst = 0;
        for cut in 0..=n {
            let mut branch = set.clone();
            let mut count = 0;
            loop {
                let replay = book.plan(&branch, 0).unwrap();
                let control = QuestionBook::bisection().plan(&branch, 0).unwrap();
                assert_eq!(
                    replay.interview.next_question(),
                    control.interview.next_question()
                );
                assert_eq!(replay.interview.branches_examined, 0);
                if count == 0 {
                    assert_eq!(replay.applied, [Some((1, 2))]);
                }
                let Some(Choice::Output(i)) = replay.interview.next_question() else {
                    break;
                };
                branch = branch
                    .select(Choice::Output(i), -7 + i128::from(i < cut))
                    .unwrap();
                count += 1;
                assert!(count <= n);
            }
            assert!(branch.question().is_none());
            worst = worst.max(count);
        }
        assert_eq!(worst, n.ilog2() as usize + 1);
    }
}

#[test]
fn reject_unbalanced_split_and_fork() {
    // One cut versus four is optimal on five positions, but fails on eight.
    let bad = trained(4);
    assert_eq!(bad.splits(), [(1, 5)]);
    let chain = binary(7, &(1..7).map(|i| (i - 1, i)).collect::<Vec<_>>());
    let set = chain
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&chain, &[0], &[])
        .unwrap()
        .unwrap();
    let miss = bad.plan(&set, 0).unwrap();
    assert_eq!(miss.rejected, 1);
    assert_eq!(miss.applied, [None]);
    assert_eq!(miss.interview.bounds(), (3, 7));
    let fork = binary(4, &[(0, 1), (0, 2), (0, 3)]);
    let set = fork
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&fork, &[0], &[])
        .unwrap()
        .unwrap();
    let fallback = trained(3).plan(&set, 64).unwrap();
    assert_eq!(fallback.applied, [None]);
    assert_eq!(
        fallback.interview.bounds(),
        set.interview(64).unwrap().bounds()
    );
    assert!(fallback.interview.branches_examined > 0);
}

#[test]
fn separate_orders_with_offsets_and_duplicate_links() {
    let mut rules = vec![];
    for base in [0, 6] {
        for i in 0..5 {
            rules.push(Difference {
                from: Input(0),
                to: Output(base + i),
                min: i as i64,
                max: i as i64 + 1,
            });
            if i > 0 {
                rules.extend(
                    [Difference {
                        from: Output(base + i - 1),
                        to: Output(base + i),
                        min: 1,
                        max: 2,
                    }; 2],
                );
            }
        }
        rules.push(Difference {
            from: Output(base + 2),
            to: Output(base + 5),
            min: 10,
            max: 10,
        });
    }
    let p = BoundsPlan::compile(1, 12, &rules).unwrap();
    let set = p
        .weighted_repair(&[0], &[])
        .unwrap()
        .optima(&p, &[0], &[])
        .unwrap()
        .unwrap();
    let r = trained(3).plan(&set, 0).unwrap();
    assert_eq!(r.applied, [Some((1, 2)); 2]);
    assert_eq!(r.interview.bounds(), (6, 6));
    assert_eq!(r.interview.branches_examined, 0);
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
