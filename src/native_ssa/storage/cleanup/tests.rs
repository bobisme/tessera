use super::*;
use crate::native_ssa::{
    llvm::{
        self,
        toolchain::{Clang, Optimization},
    },
    tests::{end, one, plain},
};
use std::{fs, path::Path, process::Command};

const BUFFER: Type = Type::Buffer(Scalar::I64);

fn fixture() -> (Module, Contracts, [FunctionId; 2], ScopeEnds) {
    let mut module = Module::default();
    let mut contracts = Contracts::new();
    let mut declare =
        |name: &str, params: &[(Type, Param)], results: &[(Type, ResultMode)], can_fail| {
            let id = module
                .declare(
                    name,
                    Signature {
                        params: params.iter().map(|p| p.0).collect(),
                        results: results.iter().map(|r| r.0).collect(),
                        effects: [Effect::Host, Effect::ReadMemory, Effect::WriteMemory].into(),
                        can_fail,
                    },
                )
                .unwrap();
            contracts.insert(
                id,
                Contract {
                    params: params.iter().map(|p| p.1).collect(),
                    results: results.iter().map(|r| r.1).collect(),
                },
            );
            id
        };
    let invalid = [(Type::BOOL, ResultMode::Scalar)];
    let root = declare("kernel", &[], &[(Type::I64, ResultMode::Scalar)], true);
    let worker_args = [(BUFFER, Param::Read), (BUFFER, Param::Write)];
    let worker = declare("worker", &worker_args, &invalid, false);
    let attempt_outer = declare("try_outer_v1", &[], &invalid, false);
    let attempt_inner = declare("try_inner_v1", &[], &invalid, false);
    let take_outer = declare(
        "take_outer_v1",
        &[],
        &[(
            BUFFER,
            ResultMode::Allocate {
                owner: Owner::Unique,
                length: Some(1),
            },
        )],
        false,
    );
    let take_inner = declare(
        "take_inner_v1",
        &[],
        &[(
            BUFFER,
            ResultMode::Allocate {
                owner: Owner::Scratch,
                length: Some(1),
            },
        )],
        false,
    );
    let release_outer = declare(
        "release_outer_v1",
        &[(BUFFER, Param::Release(Owner::Unique))],
        &[],
        false,
    );
    let release_inner = declare(
        "release_inner_v1",
        &[(BUFFER, Param::Release(Owner::Scratch))],
        &[],
        false,
    );
    let step = declare("step_v1", &worker_args, &invalid, false);
    let body = declare("kernel_body", &[], &[(Type::I64, ResultMode::Scalar)], true);
    let [outer_site, inner_site, step_site] =
        ["outer reserve", "scratch reserve", "step"].map(|operation| {
            module
                .add_failure_site(FailureSite {
                    class: crate::FailureClass::HostAbort,
                    operation: operation.into(),
                    message: None,
                    origin: None,
                })
                .unwrap()
        });
    module
        .define(worker, plain(), |b| {
            let entry = b.entry();
            let failed = one(b, entry, Op::Call(step, b.params(entry)?.to_vec()))?;
            end(b, entry, Terminator::Return(vec![failed]))
        })
        .unwrap();
    let mut ends = ScopeEnds::new();
    module
        .define(root, plain(), |b| {
            let success = b.block(&[Type::I64], plain())?;
            end(
                b,
                b.entry(),
                Terminator::TryCall {
                    callee: body,
                    args: vec![],
                    success,
                },
            )?;
            end(b, success, Terminator::Return(b.params(success)?.to_vec()))
        })
        .unwrap();
    module
        .define(body, plain(), |b| {
            let entry = b.entry();
            let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
            let one_value = one(b, entry, Op::Const(Constant::I64(1)))?;
            let iterations = one(b, entry, Op::Const(Constant::I64(2)))?;
            let failed = one(b, entry, Op::Call(attempt_outer, vec![]))?;
            let fail_outer = b.block(&[], plain())?;
            let start = b.block(&[], plain())?;
            let header = b.block(&[BUFFER, Type::I64], plain())?;
            let check_inner = b.block(&[], plain())?;
            let work = b.block(&[], plain())?;
            let fail_inner = b.block(&[], plain())?;
            let fail_step = b.block(&[], plain())?;
            let next = b.block(&[], plain())?;
            let finish = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(failed, Edge::new(fail_outer, []), Edge::new(start, [])),
            )?;
            end(
                b,
                fail_outer,
                Terminator::Fail {
                    site: outer_site,
                    lane: None,
                },
            )?;
            let outer = one(b, start, Op::Call(take_outer, vec![]))?;
            end(b, start, Terminator::Jump(Edge::new(header, [outer, zero])))?;
            let [outer, lane] = *b.params(header)? else {
                unreachable!()
            };
            let more = one(b, header, Op::Compare(Compare::Lt, lane, iterations))?;
            end(
                b,
                header,
                Terminator::Branch(more, Edge::new(check_inner, []), Edge::new(finish, [])),
            )?;
            let failed = one(b, check_inner, Op::Call(attempt_inner, vec![]))?;
            end(
                b,
                check_inner,
                Terminator::Branch(failed, Edge::new(fail_inner, []), Edge::new(work, [])),
            )?;
            end(
                b,
                fail_inner,
                Terminator::Fail {
                    site: inner_site,
                    lane: Some(lane),
                },
            )?;
            let inner = one(b, work, Op::Call(take_inner, vec![]))?;
            let failed = one(b, work, Op::Call(worker, vec![outer, inner]))?;
            end(
                b,
                work,
                Terminator::Branch(failed, Edge::new(fail_step, []), Edge::new(next, [])),
            )?;
            end(
                b,
                fail_step,
                Terminator::Fail {
                    site: step_site,
                    lane: Some(lane),
                },
            )?;
            let next_lane = one(b, next, Op::WrapAdd(lane, one_value))?;
            ends.insert(next, vec![inner]);
            end(
                b,
                next,
                Terminator::Jump(Edge::new(header, [outer, next_lane])),
            )?;
            let out = one(b, finish, Op::Load(outer, zero))?;
            end(b, finish, Terminator::Return(vec![out]))
        })
        .unwrap();
    (module, contracts, [release_outer, release_inner], ends)
}

#[test]
fn missing_loop_scope_or_release_is_rejected() {
    let (module, contracts, releases, ends) = fixture();
    let verified = module.verify().unwrap();
    assert!(matches!(
        insert(verified, &contracts, &releases, &ScopeEnds::new()),
        Err(LowerError::Storage(StorageError {
            kind: StorageProblem::ScratchBackedge(_),
            ..
        }))
    ));
    assert!(matches!(
        insert(verified, &contracts, &releases[..1], &ends),
        Err(LowerError::Storage(StorageError {
            kind: StorageProblem::MissingRelease(_),
            ..
        }))
    ));
    let lowered = insert(verified, &contracts, &releases, &ends).unwrap();
    assert_eq!(
        lowered,
        insert(
            lowered.verify().unwrap(),
            &contracts,
            &releases,
            &ScopeEnds::new()
        )
        .unwrap()
    );
}

#[test]
fn generated_normal_and_failed_exits_release_real_scratch() {
    let (module, contracts, releases, ends) = fixture();
    let lowered = insert(module.verify().unwrap(), &contracts, &releases, &ends).unwrap();
    let verified = lowered
        .verify()
        .unwrap()
        .verify_storage(&contracts)
        .unwrap();
    let admitted: Vec<_> = lowered
        .functions
        .iter()
        .filter(|f| f.body.is_none())
        .map(|f| (f.name.as_str(), &f.signature))
        .collect();
    let ir = llvm::emit(verified.ssa(), &admitted).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("cleanup.ll");
    let object = dir.path().join("cleanup.o");
    let binary = dir.path().join("cleanup-test");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native_cpu_cleanup/main.rs");
    fs::write(&source, ir).unwrap();
    let run_fixture = |backend: &str| {
        let linked = Command::new("rustc")
            .args([
                "--edition=2024",
                "--cfg",
                "test",
                "-C",
                "panic=abort",
                "-D",
                "warnings",
            ])
            .arg(&fixture)
            .arg("-C")
            .arg(format!("link-arg={}", object.display()))
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            linked.status.success(),
            "{backend}: {}",
            String::from_utf8_lossy(&linked.stderr)
        );
        let run = Command::new(&binary).output().unwrap();
        assert!(
            run.status.success(),
            "{backend}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    };
    #[cfg(feature = "native-cranelift")]
    {
        let bytes = crate::native_ssa::clif::emit(verified.ssa(), &admitted).unwrap();
        fs::write(&object, bytes).unwrap();
        run_fixture("Cranelift");
    }
    let clang = match Clang::discover() {
        Ok(clang) => clang,
        Err(llvm::toolchain::Error::Launch { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            eprintln!("skipping LLVM cleanup executable: clang-23 is unavailable");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    for level in [Optimization::O0, Optimization::O3] {
        clang.compile_object(&source, &object, level).unwrap();
        run_fixture(&format!("LLVM {level:?}"));
    }
}
