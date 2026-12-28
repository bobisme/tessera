//! What happens if [`super::super::lengths`] is wrong. Only the launcher compares the
//! lengths of named inputs, so calling the entry without it with vectors of
//! different lengths is exactly a program with a wrong witness.
use super::{
    ScalarOp, elementwise, sequence::INVALID_CURSOR, structured_tests::link, text::tests::run_fixture,
};
use super::super::lengths::{Term, Witness};
use crate::{
    FailureClass,
    native_ssa::{
        self, Constant, FunctionId, Module, Op, Terminator, Verified, storage::StorageProblem,
        storage::StorageVerified,
    },
};
use std::{fmt::Write, path::Path};

const SOURCE: &str = "main(a: Vec Int n, b: Vec Int n) → Int ←
  total ← sum(a)
  if total > 100 then 0 else sum(a × b)
";

const INTERNAL: &str = "internal error in the Tessera compiler, not in this program: it took the lengths of the two arrays on line 3 as equal";

/// The sites with this message.
fn sites(module: &Module, message: &str) -> Vec<usize> {
    let found = module.failure_sites.iter().enumerate();
    found
        .filter(|(_, site)| (site.message.as_deref()).is_some_and(|text| text.starts_with(message)))
        .map(|(index, _)| index)
        .collect()
}

/// Never take a branch to a failure with this message.
fn without_guards(module: &Module, message: &str) -> Module {
    let mut module = module.clone();
    let sites = sites(&module, message);
    let mut removed = 0;
    for function in &mut module.functions {
        let Some(body) = &mut function.body else {
            continue;
        };
        let fails: Vec<_> = body
            .blocks
            .iter()
            .map(|block| {
                let term = &block.exit.as_ref().unwrap().term;
                (term.failure()).is_some_and(|(site, _)| sites.contains(&site.0))
            })
            .collect();
        for block in &mut body.blocks {
            let Terminator::Branch(condition, bad, _) = &block.exit.as_ref().unwrap().term else {
                continue;
            };
            if fails[bad.target.1] {
                let compare = (block.instructions.iter_mut())
                    .find(|instruction| instruction.results == [*condition])
                    .expect("the comparison is in the same block");
                compare.op = Op::Const(Constant::Bool(false));
                removed += 1;
            }
        }
    }
    assert!(removed > 0, "{message}");
    module
}

/// Call the entry with each pair of vectors. It returns a number, or fails at
/// one of the sites with that message.
fn execute(module: Verified<'_>, entry: FunctionId, cases: &[(&str, &str, Result<i64, &str>)]) {
    let dir = tempfile::tempdir().unwrap();
    let mut admitted = native_ssa::sequence::admitted(module);
    admitted.extend(native_ssa::text::admitted(module));
    admitted.extend(native_ssa::rows::admitted(module));
    let mut fixture = String::from("#![allow(dead_code)]\n");
    for name in ["sequence_i64_v1", "utf8_v1", "rows_v1"] {
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
        let path = runtime.join(format!("{name}.rs"));
        writeln!(fixture, "#[path={path:?}] mod {name};").unwrap();
    }
    let id = entry.0;
    writeln!(
        fixture,
        "unsafe extern \"C\" {{ fn tessera_fn_{id}(a: *const u64, r: *mut u64, f: *mut u64) -> u32; }}\nfn main() {{"
    )
    .unwrap();
    for (a, b, expected) in cases {
        let check = match expected {
            Ok(value) => format!("assert_eq!((status, out), (0, [{value}i64 as u64]));"),
            Err(message) => format!(
                "assert_eq!((status, out), (1, [71])); assert!({:?}.contains(&failure[0]), \"{{failure:?}}\");",
                sites(&module, message)
            ),
        };
        writeln!(
            fixture,
            "{{
    let (a, b): (Vec<i64>, Vec<i64>) = (vec!{a}, vec!{b});
    let args = [a.as_ptr() as u64, a.len() as u64, b.as_ptr() as u64, b.len() as u64];
    let (mut out, mut failure) = ([71u64], [u64::MAX; 4]);
    let before = sequence_i64_v1::accounting::counts();
    let status = unsafe {{ tessera_fn_{id}(args.as_ptr(), out.as_mut_ptr(), failure.as_mut_ptr()) }};
    {check}
    let after = sequence_i64_v1::accounting::counts();
    assert_eq!(after.0 - before.0, after.1 - before.1, \"every owner is released\");
}}"
        )
        .unwrap();
    }
    fixture.push('}');
    run_fixture(dir.path(), module, &admitted, fixture);
}

fn lowered(source: &str, consume: impl FnOnce(StorageVerified<'_>, FunctionId)) {
    let dir = tempfile::tempdir().unwrap();
    let linked = link(dir.path(), source);
    (linked.with_native_values(consume)).unwrap_or_else(|failure| panic!("{failure:?}"));
}

#[test]
fn a_wrong_witness_is_an_internal_error() {
    lowered(SOURCE, |checked, entry| {
        let module = checked.ssa();
        for site in sites(&module, INTERNAL) {
            // `run` reports no failure of a program like this.
            assert_eq!(module.failure_sites[site].class, FailureClass::Diagnostic);
        }
        assert_eq!(sites(&module, INTERNAL).len(), 1);
        execute(
            module,
            entry,
            &[
                ("[1, 2]", "[3, 4]", Ok(11)),
                ("[]", "[]", Ok(0)),
                ("[1, 2]", "[3]", Err(INTERNAL)),
                ("[1, 2]", "[3, 4, 5]", Err(INTERNAL)),
                ("[1, 2]", "[]", Err(INTERNAL)),
                ("[]", "[3]", Err(INTERNAL)),
            ],
        );
    });
}

/// Without the comparison, the guard of each item still stops a read past the
/// second array. It can not see that the second one is longer, which is why
/// there is a comparison.
#[test]
fn each_item_has_a_guard_of_its_own() {
    lowered(SOURCE, |checked, entry| {
        let module = without_guards(&checked.ssa(), INTERNAL);
        let verified = module.verify().unwrap();
        verified.verify_storage(checked.contracts()).unwrap();
        execute(
            verified,
            entry,
            &[
                ("[1, 2]", "[3, 4]", Ok(11)),
                ("[1, 2]", "[3]", Err(INVALID_CURSOR)),
                ("[1, 2]", "[]", Err(INVALID_CURSOR)),
                ("[1, 2]", "[3, 4, 5]", Ok(11)),
            ],
        );
    });
}

/// The verifier knows nothing about witnesses. A build that has no guard for
/// an item is refused, with the comparison and without it.
#[test]
fn storage_without_a_guard_for_each_item_is_refused() {
    lowered(SOURCE, |checked, _| {
        let module = checked.ssa();
        let unguarded = without_guards(&module, INVALID_CURSOR);
        for module in [&unguarded, &without_guards(&unguarded, INTERNAL)] {
            let error = module
                .verify()
                .unwrap()
                .verify_storage(checked.contracts())
                .err()
                .expect("a refusal");
            assert!(
                matches!(error.kind, StorageProblem::UnprovenBounds { .. }),
                "{error}"
            );
        }
    });
}

/// Fixed lengths are proved by the type, as before.
#[test]
fn fixed_lengths_are_not_compared() {
    lowered(&SOURCE.replace("Int n", "Int 2"), |checked, _| {
        assert!(sites(&checked.ssa(), INTERNAL).is_empty());
    });
}

/// Native refuses the arithmetic itself if the lengths may differ, so only the
/// table shows which length its result has.
#[test]
fn broadcasting_keeps_only_a_length_that_it_can_not_stretch() {
    let source = "main(a: Vec Int n, b: Vec Int n, c: Vec Int m, one: Vec Int 1) → Bool ←
  toF64(sum(a + b) + sum(a - c) + sum(c × a)) + sum(one ÷ b) + toF64(sum(c + one) + sum(2 - a)) > 3
";
    let dir = tempfile::tempdir().unwrap();
    let linked = link(dir.path(), source);
    let plan = linked.function_plan().unwrap();
    let lengths = elementwise::Lazy {
        plan: &plan,
        linked: None,
        table: std::cell::OnceCell::new(),
    };
    let found: Vec<_> = (plan.steps.iter().enumerate())
        .filter(|(_, step)| matches!(step.op, ScalarOp::Elementwise(..)))
        .map(|(index, _)| match lengths.axis(index + 1, 0) {
            Term::Of(Witness::Named(name)) => name,
            Term::Of(Witness::Slot(slot, _)) if slot == index + 1 => "its own".into(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(found, ["n", "its own", "its own", "n", "m", "n"]);
}
