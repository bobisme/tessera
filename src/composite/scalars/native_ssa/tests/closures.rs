use super::*;
use crate::native_ssa::{Op, Terminator};

const SOURCE: &str = "\
make(divisor) ←
  captured ← quotient(12, divisor)
  x ↦ x * captured
main(first, second) : Int × Int → Int ←
  a ← make(first)
  b ← make(second)
  a(2) + b(3)
";

#[test]
fn escaping_lexical_closures_keep_distinct_immutable_environments() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, SOURCE).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let reference = linked.scalar_plan().unwrap();
    linked
        .with_native_ssa(|module, entry| {
            assert_eq!(entry.0, 0);
            let closures: Vec<_> = module
                .functions
                .iter()
                .filter(|function| function.name.starts_with("closure "))
                .collect();
            assert_eq!(closures.len(), 2, "{}", module.dump(None));
            for closure in closures {
                assert_eq!(
                    closure.body.as_ref().unwrap().blocks[0]
                        .metadata
                        .reason
                        .as_deref(),
                    Some("immutable closure environment words: 1"),
                );
                assert_eq!(closure.signature.params, [super::super::Type::I64; 2]);
                assert!(closure.signature.effects.is_empty());
            }
            let root = module.functions[entry.0].body.as_ref().unwrap();
            let calls: Vec<_> = root
                .blocks
                .iter()
                .filter_map(|block| match &block.exit.as_ref().unwrap().term {
                    Terminator::TryCall { args, .. } => Some(args),
                    _ => None,
                })
                .collect();
            assert_eq!(calls.len(), 2);
            assert_ne!(
                calls[0][0], calls[1][0],
                "the first word belongs to the closure environment"
            );
            assert_eq!(
                root.blocks
                    .iter()
                    .flat_map(|block| &block.instructions)
                    .filter(|inst| matches!(inst.op, Op::Checked(crate::native_ssa::Math::Div, ..)))
                    .count(),
                2
            );

            for (a, b) in [(3, 4), (4, 3), (-3, 2), (0, 3), (3, 0)] {
                let actual = eval::execute(
                    module,
                    entry,
                    &[Constant::I64(a).into(), Constant::I64(b).into()],
                    &mut [],
                    eval::Limits::default(),
                )
                .outcome;
                let actual = match actual {
                    Ok(values) => match values[..] {
                        [eval::Value::Scalar(Constant::I64(n))] => {
                            Ok((format!("⟨result: {n}⟩"), vec![]))
                        }
                        _ => panic!("{values:?}"),
                    },
                    Err(eval::EvalError::Failed { site, lane: None }) => {
                        Err(module.static_failure(site).unwrap())
                    }
                    other => panic!("{other:?}"),
                };
                let expected = reference
                    .scalar_plan()
                    .run_ordered(&format!("{a} {b}"), false, None, true, false)
                    .map_err(|failure| linked.execution_failure(failure));
                assert_eq!(actual, expected);
            }
        })
        .unwrap();
}

#[test]
fn lambda_failures_and_skipped_branches_keep_the_source_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(
        &path,
        "\
factory(n) ← x ↦ x + n
main(n) : Int → Int ←
  plus ← factory(n)
  if n = 0 then 42 else plus(1)
",
    )
    .unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    linked
        .with_native_ssa(|module, entry| {
            let run = |n| {
                eval::execute(
                    module,
                    entry,
                    &[Constant::I64(n).into()],
                    &mut [],
                    eval::Limits::default(),
                )
            };
            let skipped = run(0);
            assert_eq!(skipped.outcome, Ok(vec![Constant::I64(42).into()]));
            assert!(skipped.blocks.iter().all(|block| block.0 == entry));
            let failed = run(i64::MAX);
            let Err(eval::EvalError::Failed { site, lane: None }) = failed.outcome else {
                panic!("{failed:?}")
            };
            let failure = module.static_failure(site).unwrap();
            assert_eq!(failure.operation.as_deref(), Some("add"));
            assert_eq!(failure.declaration.unwrap().line, 1);
            assert_eq!(failure.call.unwrap().line, 4);
            assert!(failed.blocks.iter().any(|block| block.0 != entry));
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
            run_objects(
                dir.path(),
                module,
                r#"
#include <assert.h>
#include <stdint.h>
extern uint32_t tessera_fn_0(const uint64_t *, uint64_t *, uint64_t *);
int main(void) {
    uint64_t arg=INT64_MAX, out=123, fail[]={5,6,7};
    for (unsigned i=0; i<1000; i++)
        assert(tessera_fn_0(&arg,&out,fail)==1 && out==123 && fail[1]==0 && fail[2]==0);
    arg=1;
    assert(tessera_fn_0(&arg,&out,fail)==0 && out==2);
    arg=0;
    assert(tessera_fn_0(&arg,&out,fail)==0 && out==42);
}
"#,
            );
        })
        .unwrap();
}

#[test]
fn rejects_buffer_capture_before_consuming_native_ssa() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(
        &path,
        "main(s, n) : String × Int → Int ←\n  size ← x ↦ length(s) + x\n  size(n)\n",
    )
    .unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let error = linked
        .with_native_ssa_launcher(|_, _, _| panic!("buffer capture reached emission"))
        .unwrap_err();
    assert_eq!(error.class, crate::FailureClass::UnsupportedTarget);
    assert!(error.message.contains("cannot capture a buffer"), "{error}");
    assert!(error.declaration.is_some() && error.call.is_some());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn run_objects(dir: &std::path::Path, module: crate::native_ssa::Verified<'_>, source: &str) {
    crate::native_ssa::llvm::tests::with_clang(dir, &module, source);
    #[cfg(feature = "native-cranelift")]
    {
        fs::write(dir.join("fixture.c"), source).unwrap();
        fs::write(
            dir.join("clif.o"),
            crate::native_ssa::clif::emit(module, &[]).unwrap(),
        )
        .unwrap();
        crate::native_ssa::scalar_replay::run(dir, "clif.o");
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn escaped_scalar_closures_execute_through_both_emitters() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, SOURCE).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    linked
        .with_native_ssa(|module, _| {
            let source = r#"
#include <assert.h>
#include <stdint.h>
extern uint32_t tessera_fn_0(const uint64_t *, uint64_t *, uint64_t *);
int main(void) {
    uint64_t args[] = {3,4}, out = 123, fail[] = {5,6,7};
    assert(tessera_fn_0(args,&out,fail)==0 && out==17 && fail[0]==5);
    args[0]=4; args[1]=3;
    assert(tessera_fn_0(args,&out,fail)==0 && out==18);
    args[1]=0;
    assert(tessera_fn_0(args,&out,fail)==1 && out==18 && fail[1]==0 && fail[2]==0);
    assert(tessera_fn_0(args,&out,fail)==1 && out==18);
}
"#;
            run_objects(dir.path(), module, source);
        })
        .unwrap();
}
