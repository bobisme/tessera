use crate::{
    modules::Project,
    native_ssa::{Constant, eval},
};
use std::fs;

mod closures;

const EXPANDED_HELPERS: &str = "over(x) ← x + 1\nzero(x) ← quotient(1, x - x)\n\
     combine(a, b) ← a + b\n\
     main(x) : I64 → I64 ← if x = 0 then 42 else combine(over(x), zero(x))\n";

#[test]
fn expanded_helpers_preserve_order_and_failure_origins() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, EXPANDED_HELPERS).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let program = linked.composite_program_with_failure().unwrap();
    for x in [0_i64, 1, i64::MAX] {
        let reference = program
            .scalars
            .as_ref()
            .unwrap()
            .run_ordered(&x.to_string(), false, None, true, false)
            .map_err(|failure| linked.execution_failure(failure));
        let actual = linked
            .with_native_ssa(|module, entry| {
                match eval::execute(
                    module,
                    entry,
                    &[Constant::I64(x).into()],
                    &mut [],
                    eval::Limits::default(),
                )
                .outcome
                {
                    Ok(values) => {
                        assert_eq!(values, vec![Constant::I64(42).into()]);
                        Ok(("⟨result: 42⟩".to_string(), Vec::new()))
                    }
                    Err(eval::EvalError::Failed { site, lane: None }) => {
                        Err(module.static_failure(site).unwrap())
                    }
                    other => panic!("unexpected result: {other:?}"),
                }
            })
            .unwrap();
        assert_eq!(actual, reference, "input {x}");
        if let Err(failure) = actual {
            assert!(failure.declaration.is_some());
            assert!(failure.call.is_some());
            assert_eq!(
                failure.operation.as_deref(),
                Some(if x == i64::MAX { "add" } else { "quotient" })
            );
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn generated_expanded_helpers_execute_as_llvm_objects() {
    use crate::native_ssa::{SiteId, llvm};
    use std::fmt::Write;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, EXPANDED_HELPERS).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let program = linked.composite_program_with_failure().unwrap();
    linked.with_native_ssa(|module, entry| {
        let symbol = format!("tessera_fn_{}", entry.0);
        let mut fixture = format!(
            "#include <assert.h>\n#include <stdint.h>\n\
             extern uint32_t {symbol}(const uint64_t *, uint64_t *, uint64_t *);\n\
             int main(void) {{\n"
        );
        for x in [0_i64, 1, i64::MAX] {
            let reference = program.scalar_plan().unwrap()
                .run_ordered(&x.to_string(), false, None, true, false);
            writeln!(fixture, "{{ uint64_t input = {x}, out = 999, failure[3] = {{888,888,888}};").unwrap();
            match reference {
                Ok((value, warnings)) => {
                    assert!(warnings.is_empty());
                    let value = value.strip_prefix("⟨result: ").unwrap().strip_suffix('⟩').unwrap();
                    assert!(value.parse::<i64>().is_ok());
                    writeln!(fixture, "assert({symbol}(&input, &out, failure) == 0); \
                         assert(out == (uint64_t){value}); \
                         assert(failure[0] == 888 && failure[1] == 888 && failure[2] == 888);").unwrap();
                }
                Err(failure) => {
                    let failure = linked.execution_failure(failure);
                    assert!(failure.declaration.is_some() && failure.call.is_some());
                    let site = (0..module.failure_sites.len())
                        .find(|&id| module.static_failure(SiteId(id)).as_ref() == Some(&failure))
                        .expect("site must reproduce the reference failure including its spans");
                    writeln!(fixture, "assert({symbol}(&input, &out, failure) == 1); \
                         assert(out == 999 && failure[0] == {site} && failure[1] == 0 && failure[2] == 0);").unwrap();
                }
            }
            fixture.push_str("}\n");
        }
        fixture.push_str("return 0;\n}\n");
        llvm::tests::with_llvm(dir.path(), &module, &fixture);
    }).unwrap();
}

#[test]
fn recursive_helpers_are_rejected_before_lowering() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(
        &path,
        "looping(x) : Int → Int ← if x = 0 then 0 else looping(x - 1)\n\
         main(x) : Int → Int ← looping(x)\n",
    )
    .unwrap();
    let error = match Project::load(&path) {
        Err(error) => error,
        Ok(project) => match project.link() {
            Err(error) => error,
            Ok(_) => panic!("recursive helper unexpectedly accepted"),
        },
    };
    assert!(error.contains("recursive call cycle"), "{error}");
}

/// Type inference no longer gives a step a length that its operands do not
/// prove (bn-143g0), so no program reaches this refusal. Put such a type back.
#[test]
fn a_type_that_claims_a_length_is_refused() {
    use super::{Kind, Plan, extents};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    let pair =
        "main(xs, z, q) : Seq (Vec Int _) × Vec Int 2 × Seq Int → Option (Seq Int, Vec Int 2) ←";
    for (operation, source) in [
        (
            "if",
            format!("{pair} if length(xs) = 0 then Some((q, z)) else Some((z, xs[0]))\n"),
        ),
        (
            "match",
            format!("{pair}\n  match length(xs)\n    0 → Some((q, z))\n    _ → Some((z, xs[0]))\n"),
        ),
        (
            "literal",
            "main(xs, p) : Seq (Vec Int _) × Option (Seq Int, Vec Int 2) → (Seq Int, Vec Int 2) ← getOr(p, ([1], xs[0]))\n".into(),
        ),
        (
            "getOr",
            "main(xs, p) : Seq (Vec Int _) × Option (Seq Int, Vec Int 2) → (Seq Int, Vec Int 2) ← getOr(p, ([1], xs[0]))\n".into(),
        ),
    ] {
        fs::write(&path, source).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let mut plan = linked.function_plan().unwrap();
        let claims = |plan: &Plan| {
            (0..plan.steps.len())
                .filter(|&index| extents::overclaims(plan, index))
                .count()
        };
        assert_eq!(claims(&plan), 0, "{operation}");
        plan.lower_native_values(&linked).unwrap();

        // The declared type, which the result is compared with.
        let declared: Kind = plan.output_kinds[0].clone();
        let step = plan
            .steps
            .iter()
            .enumerate()
            .rposition(|(index, step)| {
                step.op.name() == operation && declared.accepts(&plan.slots[index + 1])
            })
            .unwrap();
        assert_ne!(plan.slots[step + 1], declared, "{operation}");
        plan.slots[step + 1] = declared;
        assert_eq!(claims(&plan), 1, "{operation}");
        let failure = plan.lower_native_values(&linked).unwrap_err();
        assert_eq!(failure.operation.as_deref(), Some(operation), "{failure:?}");
        assert!(failure.message.contains(extents::UNCOMPARED), "{failure:?}");
    }
}
