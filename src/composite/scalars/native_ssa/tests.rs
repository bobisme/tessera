use crate::{
    modules::Project,
    native_ssa::{Constant, eval},
};
use std::fs;

const EXPANDED_HELPERS: &str = "over(x) ← x + 1\nzero(x) ← quotient(1, x - x)\n\
     combine(a, b) ← a + b\n\
     main(x) : Int → Int ← if x = 0 then 42 else combine(over(x), zero(x))\n";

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
        llvm::tests::with_clang(dir.path(), &module, &fixture);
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

#[test]
fn retained_dense_call_uses_typed_arguments_and_checked_success() {
    use super::{Contract, Kind, Metadata, Param, ResultMode, RetainedArrayCall, Signature, Type};
    use crate::native_ssa::{Math, Op, Scalar, Terminator, eval::Buffer};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(
        &path,
        "measure(xs, ys) : Vec Int 2 × Vec Int 3 → Int ← length(xs) - length(ys)\n\
         main(xs, ys, n, mask) : Vec Int 2 × Vec Int 3 × Int × Vec Bool 1 → Int ←\n  \
           if n = 0 then 42 else measure(xs, ys) + n\n",
    )
    .unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let program = linked.composite_program_with_failure().unwrap();
    let plan = program
        .scalar_plan()
        .expect("mixed entry uses the typed scalar plan");
    let buffer = Type::Buffer(Scalar::I64);
    let mut lower = |call: RetainedArrayCall<'_>,
                     module: &mut super::Module,
                     contracts: &mut super::Contracts| {
        assert_eq!(call.callee.name(), "measure");
        assert_eq!(call.callee.arity(), 2);
        assert_eq!(call.result, &Kind::Int(None));
        for (kind, n) in call.args.iter().zip([2, 3]) {
            assert_eq!(
                **kind,
                Kind::Dense(Kind::Int(None).into(), [Some(n)].into())
            );
        }
        let span = call.origin.operation.as_ref().unwrap();
        assert_eq!(span.file.as_deref(), Some(path.as_path()));
        assert_eq!(span.line, 3);
        // This adapter supplies just the fixture's ranked length kernel. The
        // general ranked adapter must lower from the callee's private plan.
        let result = module
            .declare(
                "measure",
                Signature {
                    params: vec![buffer, buffer],
                    results: vec![Type::I64],
                    can_fail: true,
                    ..Signature::default()
                },
            )
            .map_err(super::invalid_ssa)?;
        module
            .define(result, Metadata::default(), |b| {
                let entry = b.entry();
                let [left, right] = b.params(entry)?.try_into().unwrap();
                let l = b.emit(entry, Op::Len(left), Metadata::default())?[0];
                let r = b.emit(entry, Op::Len(right), Metadata::default())?[0];
                let value = b.emit(entry, Op::Checked(Math::Sub, l, r), Metadata::default())?[0];
                b.terminate(entry, Terminator::Return(vec![value]), Metadata::default())
            })
            .map_err(super::invalid_ssa)?;
        contracts.insert(
            result,
            Contract {
                params: vec![Param::Read; 2],
                results: vec![ResultMode::Scalar],
            },
        );
        Ok(result)
    };
    let (module, entry, _) = plan
        .lower_native_ssa_with_arrays(Some(&linked), Some(&mut lower))
        .unwrap();
    assert!(
        module
            .verify()
            .unwrap()
            .dump(None)
            .contains("try.call fn0(")
    );
    for n in [0, 5] {
        let reference = plan
            .run_ordered(
                &format!("[[8,9],[2,3,4],{n},[true]]"),
                false,
                None,
                true,
                false,
            )
            .unwrap();
        let mut memory = [
            Buffer {
                element: Scalar::I64,
                cells: vec![Constant::I64(8); 2],
            },
            Buffer {
                element: Scalar::I64,
                cells: vec![Constant::I64(2); 3],
            },
            Buffer {
                element: Scalar::Bool,
                cells: vec![Constant::Bool(true)],
            },
        ];
        let execution = eval::execute(
            module.verify().unwrap(),
            entry,
            &[
                eval::Value::Buffer(0),
                eval::Value::Buffer(1),
                Constant::I64(n).into(),
                eval::Value::Buffer(2),
            ],
            &mut memory,
            eval::Limits::default(),
        );
        assert_eq!(execution.blocks.iter().any(|id| id.0 != entry), n != 0);
        let values = execution.outcome.unwrap();
        let [eval::Value::Scalar(Constant::I64(value))] = values.as_slice() else {
            panic!("expected a scalar Int, got {values:?}");
        };
        assert_eq!(reference, (format!("⟨result: {value}⟩"), Vec::new()));
    }
}
