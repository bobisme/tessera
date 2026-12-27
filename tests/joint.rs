use tessera::{Library, RankCost, parse, synthesize};
include!("support/contract.rs");

#[test]
fn multiple_shortlists_share_one_cap() {
    let fixture_header = contract!("../examples/specs/top-three-seven.tes");
    let header = format!(
        "{fixture_header}{}",
        fixture_header
            .lines()
            .filter(|line| line.starts_with("ensures shortlist"))
            .map(|line| line.replace("shortlist", "middle").replace('3', "5"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let s = synthesize(&header).unwrap();
    assert_eq!(s.graph.obligations().len(), 1);
    assert_eq!(
        s.graph.rank_cost(),
        RankCost {
            full: 0,
            bounded_entries: 7
        }
    );
    assert_eq!(
        s.graph
            .contract_sites()
            .iter()
            .filter(|c| c.claim.is_projection())
            .count(),
        2
    );
    assert!(s.source.contains("middle: top7 → take(5)"));
    let input = vec![8, 2, 9, 7, 3, 6, 1, 4, 8, 2];
    assert_eq!(
        s.graph.run(input.clone(), false),
        Library::default()
            .local(&header)
            .unwrap()
            .graph
            .run(input, false)
    );
}

#[test]
fn cli_baseline_and_joint_source() {
    for (extra, joint) in [(&["--no-joint"][..], false), (&[][..], true)] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args([
                "synth",
                "examples/specs/top-three-seven.tes",
                "--no-lean",
                "--source",
            ])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success());
        let graph = parse(&String::from_utf8(out.stdout).unwrap()).unwrap();
        assert_eq!(graph.rank_cost().full, usize::from(!joint));
    }
}

#[test]
fn joint_and_local_keep_the_same_domain() {
    let fixture_header = contract!("../examples/specs/top-three-seven.tes");
    let joint = synthesize(fixture_header).unwrap();
    let local = Library::default().local(fixture_header).unwrap();
    assert_eq!(joint.search.before, local.graph.rank_cost());
    assert_eq!(
        joint.search.after,
        RankCost {
            full: 0,
            bounded_entries: 7
        }
    );
    assert_eq!(
        local.graph.rank_cost(),
        RankCost {
            full: 1,
            bounded_entries: 0
        }
    );
    assert_eq!(joint.graph.obligations().len(), 1);
    assert!(joint.source.contains("shortlist: top7 → take(3)"));
    assert_eq!(
        joint.source,
        Library::default().enumerate(fixture_header).unwrap().source
    );
    let proof = joint.graph.plan(true);
    assert!(proof.contains("projectKeys fit enough"));
    for n in [3, 6, 7, 64] {
        let xs = (0..n).collect::<Vec<i64>>();
        let result = joint.graph.run(xs.clone(), false);
        assert_eq!(result.is_ok(), n >= 7);
        assert_eq!(result, local.graph.run(xs, false));
    }
    for edit in [
        joint.source.replace("≥ 7", "≥ 3"),
        joint.source.replace("take(7)", "take(2)"),
        joint.source.replace("take(7)", "take(8)"),
        joint.source.replace("take(3)", "take(4)"),
    ] {
        let g = parse(&edit).unwrap();
        assert!(
            !g.contract_sites().iter().any(|s| s.claim.is_projection()),
            "{edit}"
        );
    }
}

#[test]
fn keep_full_ranks_when_needed() {
    let fixture_header = contract!("../examples/specs/top-three-seven.tes");
    let large = fixture_header.replace('7', "17");
    let exposed = "requires input length ≥ 7
ensures small length = 3
ensures small smallest-of input
ensures small nondecreasing
ensures more length = 7
ensures more smallest-of input
ensures more nondecreasing
ensures all permutation-of input
ensures all nondecreasing";
    for src in [&large, exposed] {
        let s = synthesize(src).unwrap();
        assert_eq!(s.source, Library::default().local(src).unwrap().source);
        assert_eq!(s.graph.rank_cost().full, 1);
        assert!(
            !s.graph
                .contract_sites()
                .iter()
                .any(|c| c.claim.is_projection())
        );
    }
}

#[test]
fn compare_all_eight_graphs_for_three_rank_groups() {
    let mut header = "requires input distinct-count ≥ 7\n".to_owned();
    let mut branches = vec![];
    for (i, (direction, kind, order, a, b)) in [
        (
            "keysByCount(desc)",
            "most-frequent",
            "frequency-nonincreasing",
            3,
            7,
        ),
        (
            "keysByCount(asc)",
            "least-frequent",
            "frequency-nondecreasing",
            2,
            6,
        ),
        ("sort", "smallest", "nondecreasing", 2, 4),
    ]
    .into_iter()
    .enumerate()
    {
        if i == 2 {
            header.push_str("requires input length ≥ 7\n");
        }
        for (name, k) in [("small", a), ("large", b)] {
            let field = format!("{name}{i}");
            header.push_str(&format!("ensures {field} length = {k}\nensures {field} {kind}-of input\nensures {field} {order}\n"));
            if i < 2 {
                header.push_str(&format!("ensures {field} ties-by-first-occurrence\n"));
            }
        }
        branches.push((direction, a, b));
    }
    let s = synthesize(&header).unwrap();
    assert_eq!(s.search.rank_alternatives, 3);
    let mut costs = vec![];
    let xs = vec![3, 2, 7, 8, 5, 7, 1, 0, 6, 3, 3, 9];
    let expected = s.graph.run(xs.clone(), false).unwrap();
    for mask in 0..8 {
        let mut source = format!("{header}\nf(xs) ←\n  counts ← xs → frequencies\n");
        let mut fields = vec![];
        for (i, (op, a, b)) in branches.iter().enumerate() {
            let from = if i == 2 { "xs" } else { "counts" };
            let take = format!(" → take {b}");
            let (before, after) = if mask & (1 << i) == 0 {
                ("", take.as_str())
            } else {
                (take.as_str(), "")
            };
            source.push_str(&format!("  rank{i} ← {from} → {op}{before}\n"));
            fields.push(format!("small{i}: rank{i} → take {a}"));
            fields.push(format!("large{i}: rank{i}{after}"));
        }
        source.push_str(&format!("  ⟨ {} ⟩", fields.join(" ∥ ")));
        let g = parse(&source).unwrap();
        costs.push(g.rank_cost());
        assert_eq!(g.run(xs.clone(), false).unwrap(), expected);
    }
    assert_eq!(s.search.after, *costs.iter().min().unwrap());
    assert_eq!(
        s.search.after,
        RankCost {
            full: 0,
            bounded_entries: 17
        }
    );
}
