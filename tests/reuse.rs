use std::cell::RefCell;
include!("support/contract.rs");

use tessera::{
    parse,
    verification::{Backend, Batch, Claim, Evidence, Session},
};

#[derive(Default)]
struct Recorder {
    calls: RefCell<Vec<Vec<Claim>>>,
    reject_first: bool,
}

impl Backend for &Recorder {
    fn check(&mut self, claims: &[Claim]) -> Result<Batch, String> {
        let mut calls = self.calls.borrow_mut();
        calls.push(claims.to_vec());
        if self.reject_first && calls.len() == 1 {
            return Err("inconclusive".into());
        }
        Ok(claims
            .iter()
            .map(|&claim| {
                (
                    claim,
                    Evidence {
                        checker: "test".into(),
                        rule: "rank",
                        axioms: Vec::new(),
                    },
                )
            })
            .collect())
    }
}

const DAY: &str = include_str!("../examples/day1.tes");

#[test]
fn source_editions_are_checked_before_proof_reuse() {
    let graph = parse(DAY).unwrap();
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let id = tessera::modules::standalone_source_id("1", DAY);
    let other = tessera::modules::standalone_source_id("future", DAY);
    assert_ne!(id, other);
    let first = session.check_source_edition(&graph, id, "1").unwrap();
    assert_eq!(first.source_edition, Some("1"));
    assert!(first.checked > 0);
    assert!(
        session
            .check_source_edition(&graph, other, "future")
            .is_err()
    );
    let next = session.check_source(&graph, id).unwrap();
    assert_eq!(next.revision, first.revision + 1);
    assert_eq!(next.retained, first.checked);
}

#[test]
fn transitive_contract_edits_rebind_evidence_to_current_source() {
    use std::fs;
    use tessera::modules::{Project, Target};
    let tmp = tempfile::tempdir().unwrap();
    let file = |s: &str| tmp.path().join(s);
    fs::write(file("api.tes"), "pub use leaf (prefix)").unwrap();
    fs::write(
        file("app.tes"),
        "use api (prefix)\nmain(x)\n  spec\n    requires length x ≥ 5\n  ← prefix(x)",
    )
    .unwrap();
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let mut run = |min, k| {
        fs::write(file("leaf.tes"),format!("pub prefix(xs)\n  spec\n    requires length xs ≥ {min}\n    ensures length result = {k}\n  ← xs → sort → take {k}")).unwrap();
        let p = Project::load(file("app.tes")).unwrap();
        let id = p
            .verification_id(&Target {
                module: p.workspace.entry.clone(),
                definition: Some("main".into()),
            })
            .unwrap();
        let graph = parse(&p.link().unwrap().source)?;
        session.check_source(&graph, id)
    };
    let a = run(3, 3).unwrap();
    assert!(a.checked > 0);
    let b = run(4, 3).unwrap();
    assert_ne!(a.source_id, b.source_id);
    assert_eq!(b.checked, 0);
    assert_eq!(a.checked, b.retained);
    assert!(run(6, 3).unwrap_err().contains("cannot establish"));
    let c = run(4, 4).unwrap();
    assert_ne!(b.source_id, c.source_id);
    assert!(!c.inactive.is_empty() && c.checked > 0);
    let d = run(3, 3).unwrap();
    assert_eq!(a.source_id, d.source_id);
    assert!(d.restored > 0);
}

#[test]
fn projections_recheck_bounds_and_reuse_universal_laws() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let header = contract!("../examples/specs/top-three-seven.tes");
    let run = |src: &str| tessera::synthesize(src).unwrap().graph;
    let first = session.check(&run(header)).unwrap();
    assert_eq!(first.checked, 4);
    let inner = session.check(&run(&header.replace('3', "4"))).unwrap();
    assert_eq!((inner.retained, inner.checked), (4, 0));
    let outer = session.check(&run(&header.replace('7', "9"))).unwrap();
    assert_eq!((outer.retained, outer.checked), (3, 1));
    let full = session.check(&run(&header.replace('7', "17"))).unwrap();
    assert!(!full.receipts.iter().any(|r| r.claim.is_projection()));
    assert_eq!(session.check(&run(header)).unwrap().restored, 2);
}

#[test]
fn shared_frequency_receipts_follow_actual_table_identity() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let s = tessera::synthesize(contract!("../examples/specs/frequency-summary.tes")).unwrap();
    let first = session.check(&s.graph).unwrap();
    assert_eq!(first.checked, 5);
    let split = s.source.replace("rare: counts", "rare: xs → frequencies");
    let separate = session.check(&parse(&split).unwrap()).unwrap();
    assert_eq!(separate.inactive, [Claim::SharedFrequency]);
    assert_eq!(separate.retained, 4);
    let changed = s
        .source
        .replace("rare length = 3", "rare length = 2")
        .replace("asc) → take(3)", "asc) → take(2)");
    let next = session.check(&parse(&changed).unwrap()).unwrap();
    assert_eq!((next.retained, next.restored, next.checked), (3, 1, 1));
    for edit in [
        s.source
            .replace("ensures rare ties-by-first-occurrence", ""),
        s.source.replace(
            "rare: counts → keysByCount(asc)",
            "rare: counts → keysByCount(desc)",
        ),
        s.source.replace("rare length = 3", "rare length = 2"),
    ] {
        let g = parse(&edit).unwrap();
        let report = session.check(&g).unwrap();
        assert_eq!(report.contracts.len(), 1);
        assert_eq!(report.contracts[0].name, "entry.popular");
        assert!(
            !report
                .receipts
                .iter()
                .any(|r| r.claim == Claim::SharedFrequency)
        );
    }
    assert_eq!(session.check(&s.graph).unwrap().checked, 0);
    assert_eq!(recorder.calls.borrow().len(), 2);
}

#[test]
fn certify_once_across_quotas_and_revalidate_on_edits() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let mut lib = tessera::Library::default();
    let header = contract!("../examples/specs/smallest-three.tes");
    lib.add(
        "low",
        &format!(
            "{}\nlow(k, xs) ← xs → sort → take k",
            header.replace('3', "k")
        ),
    )
    .unwrap();
    let initial = session.certify(&lib).unwrap();
    assert_eq!((initial.checked, initial.contracts.len()), (1, 1));
    assert_eq!(initial.contracts[0].quota, None);
    for k in [7, 13, 17, 64] {
        let s = lib
            .synthesize(&header.replace('3', &k.to_string()))
            .unwrap();
        let r = session.check(&s.graph).unwrap();
        assert_eq!(r.contracts.len(), 2);
        assert!(r.contracts.iter().all(|c| c.quota == Some(k)));
        assert_eq!((r.retained, r.checked), (1, usize::from(k <= 16)));
        assert!(
            r.receipts
                .iter()
                .any(|r| r.issued_on == 1 && r.claim == initial.contracts[0].claim)
        );
    }
    assert_eq!(recorder.calls.borrow().len(), 3);
    let src = format!("{header}\nf(xs) ← xs → sort → take 3");
    for edited in [
        src.replace("sort → ", ""),
        src.replace("≥ 3", "≥ 4"),
        src.replace("= 3", "= 4"),
        src.replace("smallest-of", "largest-of"),
        src.replace("nondecreasing", "nonincreasing"),
        src.replace("take 3", "take 4"),
        src.replace("f(xs)", "ensures result positive\nf(xs)"),
    ] {
        let r = session.check(&parse(&edited).unwrap()).unwrap();
        assert!(r.contracts.is_empty(), "{edited}");
    }
    let restored = session.check(&parse(&src).unwrap()).unwrap();
    assert_eq!(restored.restored, 1);
    let opposite = src
        .replace("take 3", "take 3 → reverse")
        .replace("nondecreasing", "nonincreasing");
    let changed = session.check(&parse(&opposite).unwrap()).unwrap();
    assert_eq!(changed.checked, 1);
    assert_ne!(changed.contracts[0].claim, initial.contracts[0].claim);
}

#[test]
fn mixed_rules_with_one_cutoff_are_distinct() {
    let source = include_str!("../examples/prefixes.tes");
    let graph = parse(source).unwrap();
    let xs = vec![5, -1, 0, 3, 5, -2, 3, 7];
    let expected =
        "⟨frequent: [5, 3, -1], smallest: [-2, -1, 0], latest: [7, 3, -2], gains: [5, 3, 5]⟩";
    assert_eq!(graph.run(xs.clone(), false).unwrap(), expected);
    assert!(graph.run(xs, true).unwrap().ends_with(expected));
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    assert_eq!(session.check(&graph).unwrap().checked, 4);
    let change = parse(&source.replace("positive → take(3)", "positive → take(4)")).unwrap();
    let report = session.check(&change).unwrap();
    assert_eq!(
        (report.retained, report.checked, report.inactive.len()),
        (3, 1, 1)
    );
    assert_eq!(session.check(&graph).unwrap().restored, 1);
    assert_eq!(recorder.calls.borrow().len(), 2);
}

#[test]
fn partial_evidence_cannot_seed_the_cache() {
    struct Partial;
    impl Backend for Partial {
        fn check(&mut self, claims: &[Claim]) -> Result<Batch, String> {
            assert_eq!(claims.len(), 4);
            let mut batch = (&Recorder::default()).check(claims)?;
            batch.pop_last();
            Ok(batch)
        }
    }
    let mut session = Session::new(Partial);
    let g = parse(include_str!("../examples/prefixes.tes")).unwrap();
    for _ in 0..2 {
        assert!(session.check(&g).unwrap_err().contains("different set"));
    }
}

#[test]
fn receipts_survive_notation_renumbering_and_restoration() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let mut edit = |text: &str| session.check(&parse(text).unwrap()).unwrap();
    let first = edit(DAY);
    assert_eq!((first.checked, first.changed), (2, 7));
    let other = edit(include_str!("../examples/day1-other.tes"));
    assert_eq!((other.retained, other.changed), (2, 0));
    let cutoff = edit(&DAY.replacen("take(3)", "take(5)", 1));
    assert_eq!(
        (
            cutoff.changed,
            cutoff.checked,
            cutoff.retained,
            cutoff.inactive.len()
        ),
        (2, 1, 1, 1)
    );
    let moved = edit(&DAY.replace("frequencies(xs)", "xs → reverse → frequencies"));
    assert_eq!((moved.restored, moved.retained, moved.checked), (1, 1, 0));
    assert!(moved.receipts.iter().all(|r| r.issued_on == 1));
    let duplicate = edit(&DAY.replace("desc", "asc"));
    assert_eq!(
        (
            duplicate.sites.len(),
            duplicate.receipts.len(),
            duplicate.checked
        ),
        (2, 1, 0)
    );
    assert_eq!(recorder.calls.borrow().len(), 2);
}

#[test]
fn exposing_ranking_removes_site_even_if_operations_match() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let mut edit = |fields: &str| {
        session
            .check(
                &parse(&format!(
                    "f(x) ← r ← x → frequencies → keysByCount(desc) ⟨{fields}⟩"
                ))
                .unwrap(),
            )
            .unwrap()
    };
    assert_eq!(edit("top:r → take 3").checked, 1);
    let exposed = edit("top:r → take 3 ∥ all:r");
    assert_eq!(
        (exposed.changed, exposed.inactive.len(), exposed.sites.len()),
        (0, 1, 0)
    );
    assert_eq!(edit("top:r → take 3").restored, 1);
    assert_eq!(recorder.calls.borrow().len(), 1);
}

#[test]
fn failed_batches_and_other_sessions_never_supply_evidence() {
    let recorder = Recorder {
        reject_first: true,
        ..Default::default()
    };
    let graph = parse(DAY).unwrap();
    let mut session = Session::new(&recorder);
    assert!(session.check(&graph).is_err());
    let retry = session.check(&graph).unwrap();
    assert_eq!((retry.revision, retry.checked), (1, 2));
    let other = Session::new(&recorder).check(&graph).unwrap();
    assert_eq!(other.checked, 2);
    assert_eq!(recorder.calls.borrow().len(), 3);
}

#[test]
fn changed_right_operand_propagates_to_downstream_nodes() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    for k in [2, 3] {
        let graph = parse(&format!("f(x) ← x + (x → take {k}) → sum")).unwrap();
        assert_eq!(session.check(&graph).unwrap().changed, 3);
    }
    assert!(recorder.calls.borrow().is_empty());
}
