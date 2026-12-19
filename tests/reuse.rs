use std::cell::RefCell;
use tessera::{
    parse,
    verification::{Backend, Claim, Evidence, Session},
};

#[derive(Default)]
struct Recorder {
    calls: RefCell<Vec<Vec<Claim>>>,
    reject_first: bool,
}

impl Backend for &Recorder {
    fn check(&mut self, claims: &[Claim]) -> Result<Evidence, String> {
        let mut calls = self.calls.borrow_mut();
        calls.push(claims.to_vec());
        if self.reject_first && calls.len() == 1 {
            return Err("inconclusive".into());
        }
        Ok(Evidence {
            checker: "test".into(),
            rule: "rank",
            axioms: Vec::new(),
        })
    }
}

const DAY: &str = include_str!("../examples/day1.tes");

#[test]
fn receipts_survive_notation_renumbering_and_restoration() {
    let recorder = Recorder::default();
    let mut session = Session::new(&recorder);
    let mut edit = |text: &str| session.check(&parse(text).unwrap()).unwrap();
    let first = edit(DAY);
    assert_eq!((first.checked, first.changed), (2, 7));
    let glyph = edit(include_str!("../examples/day1-glyph.tes"));
    assert_eq!((glyph.retained, glyph.changed), (2, 0));
    let cutoff = edit(&DAY.replacen("take 3", "take 5", 1));
    assert_eq!(
        (
            cutoff.changed,
            cutoff.checked,
            cutoff.retained,
            cutoff.inactive.len()
        ),
        (2, 1, 1, 1)
    );
    let moved = edit(&DAY.replace("frequencies xs", "xs → reverse → frequencies"));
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
