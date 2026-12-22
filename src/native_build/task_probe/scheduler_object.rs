//! Link both native emitters against one static scheduler archive and a
//! fixed C ABI driver. The inputs below are the resume ABI, not source lowering.
use super::{Backend, Command, fs, llvm};
use crate::native_ssa::{
    BlockId, Compare, Constant, Edge, Effect, FailureSite, FunctionId, Metadata, Module, Op,
    Signature, Terminator, Type, ValueId,
    builder::Builder,
    storage::{Contract, Contracts, Param, ResultMode},
};
use std::{path::Path, process::Output};

fn emit(b: &mut Builder<'_>, block: BlockId, op: Op) -> ValueId {
    b.emit(block, op, Metadata::default()).unwrap()[0]
}

fn constant(b: &mut Builder<'_>, block: BlockId, word: i64) -> ValueId {
    emit(b, block, Op::Const(Constant::I64(word)))
}

fn branch(b: &mut Builder<'_>, block: BlockId, value: ValueId, tag: i64) -> (BlockId, BlockId) {
    let tag = constant(b, block, tag);
    let test = emit(b, block, Op::Compare(Compare::Eq, value, tag));
    let yes = b.block(&[], Default::default()).unwrap();
    let no = b.block(&[], Default::default()).unwrap();
    b.terminate(
        block,
        Terminator::Branch(test, Edge::new(yes, []), Edge::new(no, [])),
        Default::default(),
    )
    .unwrap();
    (yes, no)
}

fn reply(
    b: &mut Builder<'_>,
    block: BlockId,
    action: i64,
    next: ValueId,
    object: ValueId,
    data: i64,
) {
    let action = constant(b, block, action);
    let data = constant(b, block, data);
    let zero = constant(b, block, 0);
    b.terminate(
        block,
        Terminator::Return(vec![action, next, object, data, zero]),
        Default::default(),
    )
    .unwrap();
}

fn kernels() -> (Module, Contracts, FunctionId) {
    let mut module = Module::default();
    let mut contracts = Contracts::default();
    let params = vec![Type::I64, Type::TEXT, Type::I64, Type::TEXT, Type::I64];
    for name in ["sender", "receiver", "failure_or_effect"] {
        let function = module
            .declare(
                name,
                Signature {
                    params: params.clone(),
                    results: vec![Type::I64; 5],
                    effects: [Effect::ReadMemory].into(),
                    can_fail: name == "failure_or_effect",
                },
            )
            .unwrap();
        contracts.insert(
            function,
            Contract {
                params: vec![
                    Param::Scalar,
                    Param::Read,
                    Param::Scalar,
                    Param::Read,
                    Param::Scalar,
                ],
                results: vec![ResultMode::Scalar; 5],
            },
        );
    }
    // A test-only synchronization hook that enters both physical workers
    // while each emitted kernel has a read loan live.
    let loan = module
        .declare(
            "nc_task_probe_loan_v1",
            Signature {
                params: vec![Type::TEXT],
                results: vec![Type::I64],
                effects: [Effect::ReadMemory].into(),
                can_fail: false,
            },
        )
        .unwrap();
    contracts.insert(
        loan,
        Contract {
            params: vec![Param::Read],
            results: vec![ResultMode::Scalar],
        },
    );
    let site = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Arithmetic,
            operation: "native task child".into(),
            message: Some("checked failure".into()),
            origin: None,
        })
        .unwrap();

    module
        .define(FunctionId(0), Default::default(), |b| {
            let start = b.entry();
            let [channel, capture, tag, inbox, _] = b.params(start)?.try_into().unwrap();
            let (closed, open) = branch(b, start, tag, 3);
            let (initial, send) = branch(b, open, tag, 0);
            let length = emit(b, closed, Op::Call(loan, vec![inbox]));
            reply(b, closed, 0, length, channel, 0);
            emit(b, initial, Op::Call(loan, vec![capture]));
            reply(b, initial, 2, channel, channel, 0);
            reply(b, send, 2, channel, channel, 0);
            Ok(())
        })
        .unwrap();
    module
        .define(FunctionId(1), Default::default(), |b| {
            let start = b.entry();
            let [channel, _, tag, inbox, _] = b.params(start)?.try_into().unwrap();
            let (receive, resumed) = branch(b, start, tag, 0);
            let (received, closed) = branch(b, resumed, tag, 2);
            let length = emit(b, received, Op::Call(loan, vec![inbox]));
            let zero = constant(b, closed, 0);
            reply(b, receive, 3, channel, channel, 0);
            reply(b, received, 0, length, channel, 0);
            reply(b, closed, 0, zero, channel, 0);
            Ok(())
        })
        .unwrap();
    module
        .define(FunctionId(2), Default::default(), |b| {
            let start = b.entry();
            let [pc, capture, tag, _, word] = b.params(start)?.try_into().unwrap();
            let (finish, run) = branch(b, start, tag, 5);
            reply(b, finish, 0, word, pc, 0);
            let length = emit(b, run, Op::Call(loan, vec![capture]));
            let (fail, effect) = branch(b, run, pc, 2);
            b.terminate(
                fail,
                Terminator::Fail {
                    site,
                    lane: Some(length),
                },
                Default::default(),
            )?;
            let zero = constant(b, effect, 0);
            reply(b, effect, 4, zero, zero, 0);
            Ok(())
        })
        .unwrap();
    (module, contracts, loan)
}

fn checked(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn static_scheduler_links_and_runs_both_emitted_objects() {
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/native_scheduler_driver.c");
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("scheduler.a");
    checked(
        Command::new("rustc")
            .args([
                "--edition",
                "2024",
                "--crate-type",
                "staticlib",
                "-D",
                "warnings",
                "-C",
                "panic=abort",
                "-O",
            ])
            .arg(runtime.join("scheduler_v1.rs"))
            .arg("-o")
            .arg(&archive)
            .output()
            .unwrap(),
    );
    let (module, contracts, helper) = kernels();
    let module = module.verify().unwrap();
    let storage = module.verify_storage(&contracts).unwrap();
    let module = storage.ssa();
    let admitted = [(
        "nc_task_probe_loan_v1",
        &module.functions[helper.0].signature,
    )];
    let object = dir.path().join("kernel.o");
    for backend in [Backend::Cranelift, Backend::Llvm] {
        match backend {
            Backend::Llvm => {
                let Some(helper) = llvm::toolchain::Helper::for_tests() else {
                    continue;
                };
                let path = dir.path().join("kernel.ll");
                fs::write(&path, llvm::emit(module, &admitted).unwrap()).unwrap();
                helper
                    .compile_object(&path, &object, llvm::toolchain::Optimization::O3)
                    .unwrap();
            }
            Backend::Cranelift => {
                #[cfg(feature = "native-cranelift")]
                fs::write(
                    &object,
                    crate::native_ssa::clif::emit(module, &admitted).unwrap(),
                )
                .unwrap();
                #[cfg(not(feature = "native-cranelift"))]
                continue;
            }
        }
        let binary = dir.path().join(backend.name());
        checked(
            Command::new("cc")
                .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread", "-I"])
                .arg(&runtime)
                .arg(&fixture)
                .arg(&object)
                .arg(&archive)
                .args(["-ldl", "-lm", "-o"])
                .arg(&binary)
                .output()
                .unwrap(),
        );
        // A rendezvous regression must fail the suite rather than hang it.
        checked(
            Command::new("timeout")
                .arg("20")
                .arg(&binary)
                .current_dir(dir.path())
                .env_clear()
                .output()
                .unwrap(),
        );
    }
}
