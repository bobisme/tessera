//! What makes two bodies one function, and which calls then use it. A wrong
//! choice mostly costs a copy or a refusal, so results alone do not show it.
use super::*;
use crate::{
    FailureClass,
    modules::Project,
    native_ssa::{Block, Constant, Edge, FailureSite},
};
use std::fs;

/// How many calls each shared body has, or why the program is refused.
fn calls(source: &str) -> Result<Vec<usize>, String> {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(&entry, format!("use std.seq as seq\n{source}")).unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    linked
        .with_native_values(|checked, _| {
            let mut found = BTreeMap::new();
            let module = checked.ssa();
            let bodies = module.functions.iter().filter_map(|f| f.body.as_ref());
            for block in bodies.flat_map(|body| &body.blocks) {
                if let Terminator::TryCall { callee, .. } = block.exit.as_ref().unwrap().term {
                    *found.entry(callee).or_insert(0) += 1;
                }
            }
            found.into_values().collect()
        })
        .map_err(|failure| failure.message.to_string())
}

/// Enough steps that a body is worth sharing.
fn work() -> String {
    let terms: Vec<_> = (1..15).map(|n| format!("{n} * (k + {n})")).collect();
    terms.join(" + ")
}

/// A body appends to its first argument in place. A call that passes the same
/// value twice would lose the second one, so it is expanded and copies. Storage
/// verification refuses the program if the call is made anyway.
#[test]
fn a_value_that_is_passed_twice_is_not_used_up() {
    let program = |last: &str| {
        format!(
            "f(a, b, k) : Seq Int × Seq Int × Int → Seq Int ←
  w ← {}
  seq.append(seq.append(a, [w]), b)
main(n) : Int → (Seq Int, Seq Int, Seq Int) ←
  p ← [n, 1]
  q ← [n, 2]
  r ← [n, 3]
  s ← [n, 4]
  one ← f(p, [n], n)
  two ← f(q, [n], n + 1)
  three ← f({last}, n + 2)
  (one, two, three)
",
            work()
        )
    };
    assert_eq!(calls(&program("r, s")), Ok(vec![3]));
    assert_eq!(calls(&program("r, r")), Ok(vec![2]));
}

/// The body returns a view of its argument. If a later step updates the
/// argument, the call is expanded.
#[test]
fn a_returned_view_needs_an_owner_that_stays() {
    let program = |last: &str| {
        format!(
            "part(v, k) ←
  y ← {}
  ⟨v: Some(slice(1, 9, v)) ∥ n: y⟩
size(o) : Option String → Int ← match o
  Some(t) → length(t)
  None → 0
turn(v, k) : String × Int → Int ←
  a ← part(v, k)
  b ← part(v, k + 1)
  n ← {last}
  size(a.v) + size(b.v) + n
main(n) : Int → Int ← fold((sum, k) ↦ sum + turn(f\"0123456789{{k}}\", k), 0, seq.range(0, n))
",
            work()
        )
    };
    assert_eq!(calls(&program("length(v)")), Ok(vec![2]));
    assert_eq!(calls(&program("length(f\"{v}{k}\")")), Ok(vec![]));
}

/// Two pairs of calls run the same code, but the second pair updates its
/// arguments afterwards. Each pair keeps a body of its own, because a call uses
/// a body only if a join treats the argument as the body expects.
#[test]
fn bodies_for_different_joins_stay_apart() {
    let text = format!(
        "f(a, k) ←
  w ← {}
  x ← if w > 700 then a else [w, 2]
  fold((t, y) ↦ t + y, w, x) + length(x)
main(n) : Int → (Int, Int, Int, Int, Int, Seq Int, Seq Int) ←
  p : Seq Int ← [n, 1]
  q : Seq Int ← [n, 2]
  r : Seq Int ← [n, 3]
  s : Seq Int ← [n, 4]
  a ← f(p, n + 4)
  b ← f(q, n + 1)
  c ← f(r, n + 2)
  d ← f(s, n + 3)
  (a, b, c, d, length(p) + length(q), seq.append(r, [c]), seq.append(s, [d]))
",
        work()
    );
    assert_eq!(calls(&text), Ok(vec![2, 2]));
}

/// The body compares a length, and the module has no other comparison for the
/// step of either call. Each call counts, or the program would be refused.
#[test]
fn a_shared_body_compares_lengths_for_each_call() {
    let text = format!(
        "f(m, a, k) : Map String (Vec Int 2) × Vec Int _ × Int → Int ←
  w ← {}
  w + length(mapInsert(\"k\", a, m)) + length(m)
main(m, o, a, b) : Map String (Vec Int 2) × Map String (Vec Int 2) × Vec Int _ × Vec Int _ → Int ← f(m, a, 1) + f(o, b, 2)
",
        work()
    );
    assert_eq!(calls(&text), Ok(vec![2]));
}

/// The sites of the first body are 4 and 5, and those of its copy 7 and 8. The
/// sites 0 and 1 belong to the whole module.
fn same_sites(edit: impl Fn(&mut Body), [one, other]: [Terminator; 2]) -> bool {
    let build = |exit: Terminator| {
        let mut module = Module::default();
        for _ in 0..12 {
            let site = FailureSite {
                class: FailureClass::Arithmetic,
                operation: "add".into(),
                message: None,
                origin: None,
            };
            module.add_failure_site(site).unwrap();
        }
        let signature = Signature {
            params: vec![Type::BOOL, Type::I64],
            can_fail: true,
            ..Signature::default()
        };
        let id = module.declare("body", signature).unwrap();
        let define = |b: &mut crate::native_ssa::builder::Builder<'_>| {
            let entry = b.entry();
            let params = b.params(entry)?.to_vec();
            let one = b.emit(entry, Op::Const(Constant::I64(1)), Metadata::default())?[0];
            b.emit(entry, Op::WrapAdd(params[1], one), Metadata::default())?;
            let next = [
                b.block(&[], Metadata::default())?,
                b.block(&[], Metadata::default())?,
            ];
            let [yes, no] = next.map(|to| Edge::new(to, []));
            let branch = Terminator::Branch(params[0], yes, no);
            b.terminate(entry, branch, Metadata::default())?;
            b.terminate(next[0], exit, Metadata::default())?;
            b.terminate(next[1], Terminator::Return(vec![]), Metadata::default())
        };
        module.define(id, Metadata::default(), define).unwrap();
        module.functions.pop().unwrap().body.unwrap()
    };
    let (body, mut copy) = (build(one), build(other));
    edit(&mut copy);
    same_code(&body, &copy, &(4..6), &(7..9), 2)
}

fn fail(site: usize) -> Terminator {
    Terminator::Fail {
        site: SiteId(site),
        lane: None,
    }
}

/// A call can rename only the sites of the steps that it stands for. A body
/// that fails anywhere else would name the wrong place.
#[test]
fn equal_code_fails_at_the_same_step() {
    let same = |one, other| same_sites(|_| (), [fail(one), fail(other)]);
    assert!(same(4, 7) && same(5, 8));
    assert!(!same(4, 8) && !same(5, 7));
    // A common site stays what it is.
    assert!(same(0, 0) && same(1, 1));
    assert!(!same(0, 1) && !same(4, 1) && !same(1, 7));
    // Both name one step outside, or the copy names a step of the first body.
    for site in [2, 3, 4, 5, 6, 9, 11] {
        assert!(!same(site, site), "site {site}");
    }
    assert!(!same(4, 9) && !same(3, 7));

    // The same holds for what a call inside renames its sites to.
    let call = |to: Option<usize>| Terminator::TryCall {
        callee: FunctionId(0),
        args: (0..2).map(|at| ValueId(FunctionId(0), at)).collect(),
        success: crate::native_ssa::BlockId(FunctionId(0), 2),
        cleanup: None,
        sites: to.map(|to| SiteShift {
            from: SiteId(10),
            to: SiteId(to),
            count: 1,
        }),
    };
    let same = |one, other| same_sites(|_| (), [call(one), call(other)]);
    assert!(same(None, None) && same(Some(4), Some(7)));
    assert!(!same(None, Some(7)) && !same(Some(4), None));
    assert!(!same(Some(4), Some(8)) && !same(Some(3), Some(3)));
}

/// A body returns what it fails at and what its calls rename to, but no common
/// site. The verifier finds the same.
#[test]
fn a_body_returns_no_common_site() {
    let returned = |to: usize, count: usize, common: usize| {
        let mut module = Module::default();
        for _ in 0..8 {
            let site = FailureSite {
                class: FailureClass::Arithmetic,
                operation: "add".into(),
                message: None,
                origin: None,
            };
            module.add_failure_site(site).unwrap();
        }
        let signature = Signature {
            can_fail: true,
            ..Signature::default()
        };
        let callee = module.declare("callee", signature.clone()).unwrap();
        let id = module.declare("body", signature).unwrap();
        let define = |b: &mut crate::native_ssa::builder::Builder<'_>| {
            let entry = b.entry();
            let success = b.block(&[], Metadata::default())?;
            let call = Terminator::TryCall {
                callee,
                args: vec![],
                success,
                cleanup: None,
                sites: Some(SiteShift {
                    from: SiteId(6),
                    to: SiteId(to),
                    count,
                }),
            };
            b.terminate(entry, call, Metadata::default())?;
            b.terminate(success, fail(5), Metadata::default())
        };
        module.define(id, Metadata::default(), define).unwrap();
        returned_sites(module.functions[id.0].body.as_ref().unwrap(), common)
    };
    assert_eq!(returned(3, 2, 2), Some(3..6));
    assert_eq!(returned(3, 2, 5), Some(5..6));
    assert_eq!(returned(3, 2, 6), None);
}

#[test]
fn equal_code_has_equal_steps() {
    type Edit = fn(&mut Body);
    let same = |edit: Edit| same_sites(edit, [fail(4), fail(7)]);
    let place = |block: &mut Block| {
        let origin = Some(crate::native_ssa::OriginId(3));
        block.metadata.origin = origin;
        block.instructions[0].metadata.origin = origin;
        block.exit.as_mut().unwrap().metadata.origin = origin;
    };
    assert!(same(|_| ()));
    // Only the place in the source may differ.
    assert!(same_sites(
        |body| place(&mut body.blocks[0]),
        [fail(4), fail(7)]
    ));
    let edits: [(&str, Edit); 12] = [
        ("a constant", |b| {
            b.blocks[0].instructions[0].op = Op::Const(Constant::I64(2))
        }),
        ("an operand", |b| {
            let ValueId(id, _) = b.blocks[0].params[1];
            b.blocks[0].instructions[1].op = Op::WrapAdd(ValueId(id, 2), ValueId(id, 2));
        }),
        ("the results", |b| {
            b.blocks[0].instructions[1].results.clear()
        }),
        ("one step less", |b| drop(b.blocks[0].instructions.pop())),
        ("one block less", |b| drop(b.blocks.pop())),
        ("a type", |b| b.value_types[1] = Type::F64),
        ("a parameter", |b| b.blocks[0].params.truncate(1)),
        ("a lane", |b| {
            let lane = Some(b.blocks[0].params[1]);
            let site = SiteId(7);
            b.blocks[1].exit.as_mut().unwrap().term = Terminator::Fail { site, lane };
        }),
        ("the edges", |b| {
            let Terminator::Branch(_, yes, no) = &mut b.blocks[0].exit.as_mut().unwrap().term
            else {
                unreachable!()
            };
            std::mem::swap(yes, no);
        }),
        ("the reason of a step", |b| {
            b.blocks[0].instructions[0].metadata.reason = Some("x".into())
        }),
        ("the reason of a block", |b| {
            b.blocks[1].metadata.reason = Some("x".into())
        }),
        ("the reason of an exit", |b| {
            b.blocks[1].exit.as_mut().unwrap().metadata.reason = Some("x".into())
        }),
    ];
    for (what, edit) in edits {
        assert!(!same(edit), "{what}");
    }
}
