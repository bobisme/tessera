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

#[test]
fn retained_ranked_source_preserves_arguments_priority_lanes_and_authored_spans() {
    use crate::native_ssa::{SiteId, eval::Buffer};
    use std::fmt::Write;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let main = root.join("main.tes");
    let library = root.join("array.tes");
    fs::write(
        &library,
        "\
total(xs) : Vec I64 k → I64 ← sum(xs)
pub measure(xs, ys) : Matrix I64 1 n × Vec I64 n → I64 ← total(xs → flatten) - total(ys)
",
    )
    .unwrap();
    fs::write(
        &main,
        "\
use array (measure)
relay(xs,ys) ← measure(xs,ys)
main(xs, ys, mode, mask) : Matrix I64 1 3 × Vec I64 3 × I64 × Vec Bool 1 → I64 ←
  if mode = 0 then 42 else
    quotient(1, mode - 4) + relay(xs, ys)
",
    )
    .unwrap();
    let linked = Project::load(&main).unwrap().link().unwrap();
    let program = linked.composite_program().unwrap();
    let plan = program.scalar_plan().unwrap();
    let left_bad = [i64::MAX, 1, -1];
    let right_bad = [i64::MAX, 0, 1];
    let cases = [
        (0, left_bad, right_bad, None),
        (1, left_bad, right_bad, Some(("sum", Some(1)))),
        (2, [4, 5, 6], right_bad, Some(("sum", Some(2)))),
        (3, [i64::MAX, 0, 0], [-1, 0, 0], Some(("subtract", Some(0)))),
        (4, left_bad, right_bad, Some(("quotient", None))),
        (5, [4, 5, 6], [1, 2, 3], None),
        (5, [i64::MAX, 0, 0], [0, 0, 0], Some(("add", None))),
    ];
    linked.with_native_ranked_calls(|verified, id, decoder| {
        let module = verified.ssa();
        let symbol = format!("tessera_fn_{}", id.0);
        let mut c = format!(
            "#include <assert.h>\n#include <stdint.h>\n\
             extern uint32_t {symbol}(const uint64_t *, uint64_t *, uint64_t *);\n\
             int main(void) {{\n"
        );
        for (mode, left, right, expected_failure) in cases {
            let reference = plan.run_ordered(
                &format!("[[{left:?}],{right:?},{mode},[true]]"), false, None, true, false,
            ).map_err(|failure| linked.execution_failure(failure));
            let mut memory = [
                Buffer { element: crate::native_ssa::Scalar::I64, cells: left.map(Constant::I64).into() },
                Buffer { element: crate::native_ssa::Scalar::I64, cells: right.map(Constant::I64).into() },
                Buffer { element: crate::native_ssa::Scalar::Bool, cells: vec![Constant::Bool(true)] },
            ];
            let args = [
                eval::Value::Buffer(0), eval::Value::Buffer(1),
                Constant::I64(mode).into(), eval::Value::Buffer(2),
            ];
            let execution = eval::execute(module, id, &args, &mut memory, eval::Limits::default());
            assert_eq!(execution.blocks.iter().any(|block| block.0 != id), !matches!(mode, 0 | 4));
            let (status, value, failed_words) = match execution.outcome {
                Ok(values) => {
                    assert_eq!(expected_failure, None);
                    let [eval::Value::Scalar(Constant::I64(value))] = values.as_slice()
                        else { panic!("expected single scalar result: {values:?}") };
                    assert_eq!(reference, Ok((format!("⟨result: {value}⟩"), vec![])));
                    (0, *value as u64, [91, 92, 93])
                }
                Err(eval::EvalError::Failed { site, lane }) => {
                    let failure = decoder.decode(module, site, lane).unwrap();
                    let (operation, wanted_lane) = expected_failure.unwrap();
                    assert_eq!(lane, wanted_lane);
                    assert_eq!(failure.operation.as_deref(), Some(operation));
                    if lane.is_some() {
                        assert_eq!(failure.declaration.as_ref().unwrap().file.as_ref(), Some(&library));
                        assert_eq!(failure.call.as_ref().unwrap().file.as_ref(), Some(&main));
                        assert!(!failure.related.is_empty(), "nested source provenance must survive the crossing");
                        assert!(decoder.decode(module, site, Some(-1)).is_none());
                        assert!(decoder.decode(module, site, Some(3)).is_none());
                        assert!(decoder.decode(module, site, None).is_none());
                    }
                    assert_eq!(reference, Err(failure), "mode {mode}");
                    (1, 81, [site.0 as u64, u64::from(lane.is_some()), lane.unwrap_or(0) as u64])
                }
                other => panic!("unexpected retained-call outcome: {other:?}"),
            };
            writeln!(c, "{{ uint64_t left[] = {{{}ULL,{}ULL,{}ULL}}; \
                uint64_t right[] = {{{}ULL,{}ULL,{}ULL}}; uint8_t mask = 1; \
                uint64_t args[] = {{(uintptr_t)left,3,(uintptr_t)right,3,{mode},(uintptr_t)&mask,1}}; \
                uint64_t out[] = {{81,82}}, fail[] = {{91,92,93,94}}; \
                assert({symbol}(args,out,fail)=={status}); \
                assert(out[0]=={value}ULL && out[1]==82 && fail[0]=={} && fail[1]=={} && fail[2]=={} && fail[3]==94); }}",
                left[0] as u64, left[1] as u64, left[2] as u64,
                right[0] as u64, right[1] as u64, right[2] as u64,
                failed_words[0], failed_words[1], failed_words[2],
            ).unwrap();
        }
        assert!(decoder.decode(module, SiteId(usize::MAX), None).is_none());
        c.push_str("return 0;\n}\n");
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        crate::native_ssa::llvm::tests::with_llvm(&root, &module, &c);
        #[cfg(all(feature = "native-cranelift", target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        {
            let object = crate::native_ssa::clif::emit(module, &[]).unwrap();
            fs::write(root.join("ranked.o"), object).unwrap();
            fs::write(root.join("ranked.c"), c).unwrap();
            let link = std::process::Command::new("cc").current_dir(&root)
                .args(["-std=c11", "-Werror", "ranked.c", "ranked.o", "-o", "ranked"])
                .output().unwrap();
            assert!(link.status.success(), "{}", String::from_utf8_lossy(&link.stderr));
            let output = std::process::Command::new(root.join("ranked")).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        }
    }).unwrap();
}

#[test]
fn retained_ranked_calls_refuse_dynamic_shapes_and_dense_intermediates_before_execution() {
    use crate::FailureClass;
    for (argument, body, reason) in [
        ("Vec Int m", "sum(xs)", "does not support input type"),
        ("Vec Int 3", "sum(xs²)", "materialized dense intermediate"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entry.tes");
        fs::write(
            &path,
            format!(
                "measure(xs) : Vec Int n → Int ← {body}\n\
             main(xs, mask) : {argument} × Vec Bool 1 → Int ← if true then 0 else measure(xs)\n"
            ),
        )
        .unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let error = linked
            .with_native_ranked_calls(|_, _, _| {
                panic!("unsupported ranked call reached an emitter")
            })
            .unwrap_err();
        assert_eq!(error.class, FailureClass::UnsupportedTarget);
        assert!(error.message.contains(reason), "{}", error.message);
        assert_eq!(
            error.declaration.unwrap().file.as_deref(),
            Some(path.as_path())
        );
    }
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
