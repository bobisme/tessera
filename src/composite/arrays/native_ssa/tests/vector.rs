//! Vector layout kernels against the storage verifier.
use super::*;
use ssa::storage::Param;
use ssa::{Op, Type};

const PROGRAMS: &[&str] = &[
    "x → abs",
    "x → sign",
    "x → reverse",
    "x → sort",
    "x → sort → reverse → take 2",
    "x → product",
    "x → lagDiff 2",
    "x → windowSum 3",
    "x → rowSum 3",
    "x → scanSum",
    "x ÷ length x",
    "x ÷ (x → reverse)",
    "sum (x ÷ length x)",
    "∑i,j (x[i] - x[j])²",
    "x → frequencies → keysByCount(desc)",
    "x → frequencies → keysByCount(asc) → take 2",
];

#[test]
fn storage_verifier_rejects_corrupted_vector_kernels() {
    // Stores into the borrowed input, then accesses at an unproven index.
    let mut rejected = [0; 2];
    for body in PROGRAMS {
        let program = Program::parse(&format!("f(x) ← {body}\n")).unwrap();
        let entry = program.native_array(None).unwrap();
        assert!(!entry.storage.is_empty(), "{body}");
        gradient::verify_kernels(&entry.module, &entry.storage).unwrap();
        for (id, contract) in &entry.storage {
            let original = entry.module.functions[id.0].body.as_ref().unwrap();
            let params = &original.blocks[0].params;
            let loan = contract.params.iter().position(|mode| *mode == Param::Read);
            let loan = loan.map(|at| params[at]).unwrap();
            let same = original.value_types[loan.1];
            // An `i64` defined in the entry block with no bound facts.
            let index = original.blocks[0]
                .instructions
                .iter()
                .find(|at| matches!(at.op, Op::Len(_)))
                .map(|at| at.results[0]);
            let mut reject = |kind: usize, body: ssa::Body| {
                let mut module = entry.module.clone();
                module.functions[id.0].body = Some(body);
                let verified = gradient::verify_kernels(&module, &entry.storage);
                assert!(verified.is_err(), "{id} accepted corruption {kind}");
                rejected[kind] += 1;
            };
            for block in 0..original.blocks.len() {
                for at in 0..original.blocks[block].instructions.len() {
                    let mut body = original.clone();
                    match &mut body.blocks[block].instructions[at].op {
                        Op::Store(buffer, ..) if original.value_types[buffer.1] == same => {
                            *buffer = loan;
                            reject(0, body);
                        }
                        Op::Load(_, old) if index.is_some() => {
                            assert_eq!(original.value_types[old.1], Type::I64);
                            *old = index.unwrap();
                            reject(1, body);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    assert!(rejected.iter().all(|&count| count > 10), "{rejected:?}");
}

#[test]
fn the_kernel_runner_refuses_vector_layouts() {
    let program = Program::parse("f(x) ← x → reverse\n").unwrap();
    let entry = program.native_array(None).unwrap();
    let Err(error) = entry.bind_flat(1, "") else {
        panic!("only the packaged launcher runs vector layouts");
    };
    assert_eq!(error.class, FailureClass::UnsupportedTarget);
}
