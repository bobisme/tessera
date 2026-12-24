use super::*;
use crate::native_ssa::{
    Effect, FailureSite, Module, SiteId,
    eval::{self, EvalError, Limits, Value as EvalValue},
    tests::{end, nested_loops, one, plain},
};
use std::{fmt::Write, fs, process::Command};

pub(in crate::native_ssa) fn run_object(object: &[u8], functions: &[FunctionId], c_main: &str) {
    run_object_with(object, functions, c_main, &[]);
}

pub(in crate::native_ssa) fn run_object_with(
    object: &[u8],
    functions: &[FunctionId],
    c_main: &str,
    libraries: &[&str],
) {
    let dir = tempfile::tempdir().unwrap();
    let mut c = String::from("#include <assert.h>\n#include <stdint.h>\n#include <stddef.h>\n");
    for &FunctionId(id) in functions {
        writeln!(
            c,
            "extern uint32_t tessera_fn_{id}(const uint64_t *, uint64_t *, uint64_t *);"
        )
        .unwrap();
    }
    c.push_str(c_main);
    fs::write(dir.path().join("test.c"), c).unwrap();
    fs::write(dir.path().join("kernels.o"), object).unwrap();
    let link = Command::new("cc")
        .current_dir(dir.path())
        .args(["-std=c11", "-Werror", "test.c", "kernels.o", "-o", "test"])
        .args(libraries)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let execution = Command::new(dir.path().join("test"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        execution.status.success(),
        "{}: {}",
        execution.status,
        String::from_utf8_lossy(&execution.stderr)
    );
}

fn bits(value: EvalValue) -> u64 {
    match value {
        EvalValue::Scalar(Constant::I64(value)) => value as u64,
        EvalValue::Scalar(Constant::F32(value)) => u64::from(value),
        EvalValue::Scalar(Constant::F64(value)) => value,
        EvalValue::Scalar(Constant::Bool(value)) => u64::from(value),
        EvalValue::Buffer(_) => panic!("fixture requires scalar bits"),
    }
}

#[test]
fn converts_signed_integers() {
    for ty in [Type::F64, Type::F32] {
        let (module, id, main) = crate::native_ssa::tests::conversion_fixture(ty);
        run_object(&emit(module.verify().unwrap(), &[]).unwrap(), &[id], &main);
    }
}

#[test]
fn checked_f32_to_i64_rejects_inexact_and_unrepresentable_values() {
    let (module, id, main) = crate::native_ssa::tests::f32_to_i64_fixture();
    run_object(&emit(module.verify().unwrap(), &[]).unwrap(), &[id], &main);
}

#[test]
fn checked_exp_calls_the_c_library_and_flags_nonfinite_results() {
    let (module, id, main) = crate::native_ssa::tests::exp_fixture();
    let object = emit(module.verify().unwrap(), &[]).unwrap();
    // Without libm the import stays unresolved: the object does not embed
    // its own approximation.
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("kernels.o"), &object).unwrap();
    let symbols = Command::new("nm")
        .arg("-u")
        .arg(dir.path().join("kernels.o"))
        .output()
        .unwrap();
    assert!(symbols.status.success());
    let undefined = String::from_utf8(symbols.stdout).unwrap();
    assert_eq!(
        undefined.split_whitespace().collect::<Vec<_>>(),
        ["U", "exp"],
        "{undefined}"
    );
    run_object_with(&object, &[id], &main, &["-lm"]);
}

#[test]
fn f32_exp_and_log_match_the_reference_bits() {
    let (module, ids, main) = crate::native_ssa::tests::float_math_fixture();
    let object = emit(module.verify().unwrap(), &[]).unwrap();
    run_object_with(&object, &ids, &main, &["-lm"]);
}

#[test]
fn square_root_hypot_and_sign_bit_match_the_reference_bits() {
    let (module, ids, main) = crate::native_ssa::tests::real_ops_fixture();
    let object = emit(module.verify().unwrap(), &[]).unwrap();
    run_object_with(&object, &ids, &main, &["-lm"]);
}

#[test]
fn checked_math_matches_reference_at_each_width() {
    use Constant::{F32, F64, I64};
    let mut module = Module::default();
    let mut ids = Vec::new();
    let mut cases = Vec::new();
    for (ty, inputs) in [
        (
            Type::I64,
            [
                I64(i64::MIN),
                I64(i64::MAX),
                I64(-1),
                I64(0),
                I64(1),
                I64(2),
            ],
        ),
        (
            Type::F32,
            [
                F32(f32::MAX.to_bits()),
                F32(16_777_216f32.to_bits()),
                F32((-0.0f32).to_bits()),
                F32(0),
                F32(1f32.to_bits()),
                F32(2f32.to_bits()),
            ],
        ),
        (
            Type::F64,
            [
                F64(f64::MAX.to_bits()),
                F64(16_777_216f64.to_bits()),
                F64((-0.0f64).to_bits()),
                F64(0),
                F64(1f64.to_bits()),
                F64(2f64.to_bits()),
            ],
        ),
    ] {
        for op in [Math::Add, Math::Sub, Math::Mul, Math::Div] {
            let id = module
                .declare(
                    format!("{ty}_{}", op.name()),
                    Signature {
                        params: vec![ty, ty],
                        results: vec![ty, Type::BOOL, Type::BOOL],
                        ..Signature::default()
                    },
                )
                .unwrap();
            module
                .define(id, plain(), |b| {
                    let block = b.entry();
                    let [lhs, rhs] = b.params(block)?[..] else {
                        unreachable!()
                    };
                    let mut values = b.emit(block, Op::Checked(op, lhs, rhs), plain())?;
                    values.push(one(b, block, Op::Compare(Compare::Lt, lhs, rhs))?);
                    end(b, block, Terminator::Return(values))
                })
                .unwrap();
            ids.push(id);
            cases.extend(inputs.into_iter().flat_map(|lhs| {
                inputs
                    .into_iter()
                    .map(move |rhs| (id, [lhs.into(), rhs.into()]))
            }));
        }
    }
    let verified = module.verify().unwrap();
    let mut c = String::from("int main(void) { uint64_t out[3], fail[3] = {8,9,10};\n");
    for (FunctionId(id), args) in cases {
        let run = eval::execute(verified, FunctionId(id), &args, &mut [], Limits::default());
        let expected = run.outcome.unwrap();
        let [lhs, rhs] = args.map(bits);
        writeln!(
            c,
            "assert(tessera_fn_{id}((uint64_t[]){{{lhs:#x}ULL,{rhs:#x}ULL}},out,fail)==0);"
        )
        .unwrap();
        for (index, value) in expected.into_iter().enumerate() {
            writeln!(c, "assert(out[{index}]=={:#x}ULL);", bits(value)).unwrap();
        }
    }
    c.push_str("assert(fail[0]==8 && fail[1]==9 && fail[2]==10); }");
    run_object(&emit(verified, &[]).unwrap(), &ids, &c);
}

#[test]
fn branches_and_memory_match_reference_failure_and_effect_prefix() {
    let mut module = nested_loops();
    let buffer = Type::Buffer(Scalar::I64);
    for operation in ["first", "second"] {
        module
            .add_failure_site(FailureSite {
                class: crate::FailureClass::Bounds,
                operation: operation.into(),
                message: None,
                origin: None,
            })
            .unwrap();
    }
    let id = module
        .declare(
            "stage",
            Signature {
                params: vec![buffer, Type::I64],
                results: vec![Type::I64, Type::I64, Type::BOOL],
                effects: [Effect::ReadMemory, Effect::WriteMemory].into(),
                can_fail: true,
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [stage, index] = b.params(entry)?[..] else {
                unreachable!()
            };
            // The load uses an SSA definition from a higher-numbered dominator.
            let load = b.block(&[], plain())?;
            let store = b.block(&[], plain())?;
            let empty = b.block(&[], plain())?;
            let invalid = b.block(&[], plain())?;
            let len = one(b, entry, Op::Len(stage))?;
            let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
            let is_empty = one(b, entry, Op::Compare(Compare::Eq, len, zero))?;
            end(
                b,
                entry,
                Terminator::Branch(is_empty, Edge::new(empty, []), Edge::new(store, [])),
            )?;
            let marker = one(b, store, Op::Const(Constant::I64(99)))?;
            one(b, store, Op::Store(stage, zero, marker))?;
            let failed = one(b, store, Op::Store(stage, index, len))?;
            end(
                b,
                store,
                Terminator::Branch(failed, Edge::new(invalid, []), Edge::new(load, [])),
            )?;
            let mut values = b.emit(load, Op::Load(stage, index), plain())?;
            values.insert(0, marker);
            end(b, load, Terminator::Return(values))?;
            end(
                b,
                empty,
                Terminator::Fail {
                    site: SiteId(0),
                    lane: None,
                },
            )?;
            end(
                b,
                invalid,
                Terminator::Fail {
                    site: SiteId(1),
                    lane: Some(index),
                },
            )
        })
        .unwrap();
    let verified = module.verify().unwrap();
    let mut c = String::from("int main(void) {\n");
    for (outer, inner) in [(2, 3), (0, 3), (3, -1)] {
        let result = eval::execute(
            verified,
            FunctionId(0),
            &[Constant::I64(outer).into(), Constant::I64(inner).into()],
            &mut [],
            Limits::default(),
        )
        .outcome
        .unwrap();
        writeln!(c, "{{ uint64_t out=42, fail[3]={{42,42,42}}; assert(tessera_fn_0((uint64_t[]){{{outer},{inner}}},&out,fail)==0 && out=={}); }}", bits(result[0])).unwrap();
    }
    for (index, count) in [(0, 0), (-1, 2), (2, 2), (i64::MAX, 2), (0, 2), (1, 2)] {
        use Constant::I64;
        let mut memory = [eval::Buffer {
            element: Scalar::I64,
            cells: vec![I64(7); count],
        }];
        let result = eval::execute(
            verified,
            id,
            &[EvalValue::Buffer(0), I64(index).into()],
            &mut memory,
            Limits::default(),
        );
        let (expected_status, out, fail, trace): (u32, _, _, &[_]) = match result.outcome {
            Ok(out) => (
                0,
                out.into_iter().map(bits).collect::<Vec<_>>(),
                [42; 3],
                &[0, 2, 1],
            ),
            Err(EvalError::Failed { site, lane }) => (
                1,
                vec![42; 3],
                [
                    site.0 as u64,
                    u64::from(lane.is_some()),
                    lane.unwrap_or(0) as u64,
                ],
                if lane.is_some() { &[0, 2, 4] } else { &[0, 3] },
            ),
            other => panic!("unexpected reference outcome: {other:?}"),
        };
        assert_eq!(
            result
                .blocks
                .iter()
                .map(|block| block.1)
                .collect::<Vec<_>>(),
            trace
        );
        let address = if count == 0 {
            "0"
        } else {
            "(uintptr_t)&stage[1]"
        };
        writeln!(
            c,
            "{{ uint64_t stage[]={{313,7,7,313}}, out[]={{42,42,42}}, fail[]={{42,42,42}};"
        )
        .unwrap();
        writeln!(c, "assert(tessera_fn_1((uint64_t[]){{{address},{count},{:#x}ULL}},out,fail)=={expected_status});", index as u64).unwrap();
        for (i, (out, fail)) in out.into_iter().zip(fail).enumerate() {
            writeln!(
                c,
                "assert(out[{i}]=={out:#x}ULL && fail[{i}]=={fail:#x}ULL);"
            )
            .unwrap();
        }
        for (i, &cell) in memory[0].cells.iter().enumerate() {
            writeln!(c, "assert(stage[{}]=={});", i + 1, bits(cell.into())).unwrap();
        }
        c.push_str("assert(stage[0]==313 && stage[3]==313); }\n");
    }
    c.push('}');
    run_object(&emit(verified, &[]).unwrap(), &[FunctionId(0), id], &c);
}

#[test]
fn calls_link_internal_and_admitted_runtime_symbols_with_typed_words() {
    let mut module = Module::default();
    let buffer = Type::Buffer(Scalar::Bool);
    let signature = Signature {
        params: vec![Type::F32, buffer, Type::F64],
        results: vec![buffer, Type::F32, Type::F64, Type::BOOL],
        effects: [Effect::Host].into(),
        can_fail: false,
    };
    let external = module.declare("nc_probe_v1", signature.clone()).unwrap();
    let wrapper = module.declare("wrapper", signature.clone()).unwrap();
    let internal = module.declare("internal", signature.clone()).unwrap();
    for (id, callee) in [(wrapper, internal), (internal, external)] {
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let args = b.params(entry)?.to_vec();
                let results = b.emit(entry, Op::Call(callee, args), plain())?;
                end(b, entry, Terminator::Return(results))
            })
            .unwrap();
    }
    let verified = module.verify().unwrap();
    assert!(
        matches!(emit(verified, &[]), Err(Error::RuntimeSymbol { function, .. }) if function == external)
    );
    assert!(matches!(
        emit(verified, &[("nc_probe_v1", &Signature::default())]),
        Err(Error::RuntimeSymbol { function, .. }) if function == external
    ));
    run_object(
        &emit(verified, &[("nc_probe_v1", &signature)]).unwrap(),
        &[wrapper],
        r#"
uint32_t nc_probe_v1(const uint64_t *args, uint64_t *out, uint64_t *fail) {
    assert(args[0]==0x80000000 && args[2]==2 && args[3]==0x8000000000000000ULL);
    assert(((const uint8_t *)(uintptr_t)args[1])[1]==1);
    assert((uintptr_t)args % 8 == 0 && (uintptr_t)out % 8 == 0 && (uintptr_t)fail % 8 == 0);
    assert(args[1]!=0 && args!=out && args!=fail && out!=fail);
    out[0]=args[1]; out[1]=args[2]; out[2]=args[0]; out[3]=args[3]; out[4]=1;
    return 0;
}
int main(void) {
    uint8_t data[] = {0,1};
    const uint64_t args[] = {0x80000000,(uintptr_t)data,2,0x8000000000000000ULL};
    uint64_t out[] = {99,99,99,99,99,99}, fail[] = {42,42,42};
    assert(tessera_fn_1(args,out,fail)==0);
    assert(out[0]==args[1] && out[1]==2 && out[2]==args[0] && out[3]==args[3]);
    assert(out[4]==1 && out[5]==99 && fail[0]==42 && fail[1]==42 && fail[2]==42);
}
"#,
    );
}

#[test]
fn empty_word_arrays_and_unversioned_symbols() {
    let mut module = Module::default();
    let id = module.declare("empty", Signature::default()).unwrap();
    module
        .define(id, plain(), |b| {
            end(b, b.entry(), Terminator::Return(vec![]))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    run_object(
        &emit(verified, &[]).unwrap(),
        &[id],
        "int main(void) { uint64_t fail[3]={4,5,6}; assert(tessera_fn_0(NULL,NULL,fail)==0); assert(fail[0]==4 && fail[1]==5 && fail[2]==6); }",
    );
    let unsupported = module.declare("unversioned", Signature::default()).unwrap();
    assert!(matches!(
        emit(module.verify().unwrap(), &[("unversioned", &Signature::default())]),
        Err(Error::RuntimeSymbol { function, .. }) if function == unsupported
    ));
}

/// A release of an owner that is always empty has no code. This one would not
/// even link.
#[test]
fn releases_of_empty_owners_leave_no_call() {
    use crate::native_ssa::{
        storage::{Contract, Contracts},
        text,
    };
    let mut module = Module::default();
    let mut contracts = Contracts::new();
    let release = text::Helper::Release
        .declare(&mut module, &mut contracts)
        .unwrap();
    let signature = Signature {
        effects: module.functions[release.0].signature.effects.clone(),
        ..Signature::default()
    };
    let id = module.declare("empty", signature).unwrap();
    let contract = Contract {
        params: vec![],
        results: vec![],
    };
    contracts.insert(id, contract);
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let owner = one(b, entry, Op::EmptyOwner(Type::TEXT))?;
            b.emit(entry, Op::Call(release, vec![owner]), plain())?;
            end(b, entry, Terminator::Return(vec![]))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    verified.verify_storage(&contracts).unwrap();
    run_object(
        &emit(verified, &text::admitted(verified)).unwrap(),
        &[id],
        "int main(void) { assert(tessera_fn_1(NULL,NULL,NULL)==0); }",
    );
}

/// An owner that is empty on only one path to its release is still released on
/// the other. Every path here releases the copy exactly once.
#[test]
fn owners_that_are_empty_on_some_paths_are_released() {
    use crate::native_ssa::{
        storage::{Contract, Contracts, Param},
        text::{self, Helper},
    };
    let mut module = Module::default();
    let mut contracts = Contracts::new();
    let [release, copy] = [Helper::Release, Helper::Copy]
        .map(|helper| helper.declare(&mut module, &mut contracts).unwrap());
    let effects = [release, copy].map(|id| module.functions[id.0].signature.effects.clone());
    let signature = Signature {
        params: vec![Type::BOOL, Type::TEXT],
        effects: effects.into_iter().flatten().collect(),
        ..Signature::default()
    };
    let id = module.declare("some", signature).unwrap();
    let contract = Contract {
        params: vec![Param::Scalar, Param::Read],
        results: vec![],
    };
    contracts.insert(id, contract);
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [keep, text] = b.params(entry)?[..] else {
                unreachable!()
            };
            let owner = b.emit(entry, Op::Call(copy, vec![text]), plain())?[0];
            let kept = b.block(&[], plain())?;
            let dropped = b.block(&[], plain())?;
            let join = b.block(&[Type::TEXT], plain())?;
            let branch = Terminator::Branch(keep, Edge::new(kept, []), Edge::new(dropped, []));
            end(b, entry, branch)?;
            end(b, kept, Terminator::Jump(Edge::new(join, [owner])))?;
            b.emit(dropped, Op::Call(release, vec![owner]), plain())?;
            let empty = one(b, dropped, Op::EmptyOwner(Type::TEXT))?;
            end(b, dropped, Terminator::Jump(Edge::new(join, [empty])))?;
            let either = b.params(join)?[0];
            b.emit(join, Op::Call(release, vec![either]), plain())?;
            end(b, join, Terminator::Return(vec![]))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    verified.verify_storage(&contracts).unwrap();
    run_object(
        &emit(verified, &text::admitted(verified)).unwrap(),
        &[id],
        r#"
static int calls;
static uint64_t seen[2];
static const uint8_t data[3], copied[3];
uint32_t nc_utf8_copy_v1(const uint64_t *args, uint64_t *out, uint64_t *fail) {
    (void)fail;
    assert(args[0]==(uintptr_t)data);
    out[0]=(uintptr_t)copied; out[1]=args[1]; out[2]=0;
    return 0;
}
uint32_t nc_utf8_release_v1(const uint64_t *args, uint64_t *out, uint64_t *fail) {
    (void)out; (void)fail;
    calls++; seen[0]=args[0]; seen[1]=args[1];
    return 0;
}
int main(void) {
    for (uint64_t keep=0; keep<2; keep++) {
        uint64_t args[]={keep,(uintptr_t)data,3}, out[1], fail[3];
        calls=0;
        assert(tessera_fn_2(args,out,fail)==0);
        assert(calls==1 && seen[0]==(uintptr_t)copied && seen[1]==3);
        args[2]=0; calls=0;
        assert(tessera_fn_2(args,out,fail)==0 && calls==0);
    }
}
"#,
    );
}

#[test]
fn selected_buffers_use_element_width_and_zero_invalid_loads() {
    let mut module = Module::default();
    let mut ids = Vec::new();
    for scalar in [Scalar::Bool, Scalar::F32, Scalar::F64] {
        let element = Type::Scalar(scalar);
        let buffer = Type::Buffer(scalar);
        let id = module
            .declare(
                scalar.name(),
                Signature {
                    params: vec![buffer, buffer, Type::BOOL, Type::I64, element],
                    results: vec![element, Type::BOOL, Type::BOOL],
                    effects: [Effect::ReadMemory, Effect::WriteMemory].into(),
                    can_fail: false,
                },
            )
            .unwrap();
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let [dst, other, select, index, value] = b.params(entry)?[..] else {
                    unreachable!()
                };
                let selected = one(b, entry, Op::Select(select, dst, other))?;
                let access = b.block(&[buffer], plain())?;
                end(b, entry, Terminator::Jump(Edge::new(access, [selected])))?;
                let target = b.params(access)?[0];
                let store_failed = one(b, access, Op::Store(target, index, value))?;
                let mut results = b.emit(access, Op::Load(target, index), plain())?;
                results.push(store_failed);
                end(b, access, Terminator::Return(results))
            })
            .unwrap();
        ids.push(id);
    }
    run_object(
        &emit(module.verify().unwrap(), &[]).unwrap(),
        &ids,
        r#"
typedef uint32_t (*kernel)(const uint64_t *, uint64_t *, uint64_t *);
void check(kernel fn, void *stage, uint64_t bits) {
    uint64_t args[] = {(uintptr_t)stage,2,0,0,1,1,bits};
    uint64_t out[3], fail[] = {42,42,42};
    assert(fn(args,out,fail)==0 && out[0]==bits && out[1]==0 && out[2]==0);
    args[4]=0; /* Select the null empty buffer, not the writable stage. */
    args[5]=0;
    assert(fn(args,out,fail)==0 && out[0]==0 && out[1]==1 && out[2]==1);
    args[4]=1;
    args[5]=UINT64_MAX; /* Negative index against a nonempty buffer. */
    assert(fn(args,out,fail)==0 && out[0]==0 && out[1]==1 && out[2]==1);
    assert(fail[0]==42 && fail[1]==42 && fail[2]==42);
}
int main(void) {
    uint8_t a[] = {0,0,0};
    float b[] = {1.0f,1.0f,1.0f};
    double c[] = {1.0,1.0,1.0};
    check(tessera_fn_0,a,1);
    check(tessera_fn_1,b,0x80000000);
    check(tessera_fn_2,c,0x8000000000000000ULL);
    assert(a[0]==0 && a[1]==1 && a[2]==0);
    assert(b[0]==1.0f && b[1]==0.0f && b[2]==1.0f);
    assert(c[0]==1.0 && c[1]==0.0 && c[2]==1.0);
}
"#,
    );
}

#[test]
fn loop_records_the_reference_block_trace() {
    use Constant::I64;
    let mut module = Module::default();
    let id = module
        .declare(
            "trace",
            Signature {
                params: vec![Type::Buffer(Scalar::I64), Type::I64],
                effects: [Effect::WriteMemory].into(),
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [trace, limit] = b.params(entry)?[..] else {
                unreachable!()
            };
            let header = b.block(&[Type::I64], plain())?;
            let step = b.block(&[], plain())?;
            let done = b.block(&[], plain())?;
            let zero = one(b, entry, Op::Const(I64(0)))?;
            let unit = one(b, entry, Op::Const(I64(1)))?;
            one(b, entry, Op::Store(trace, zero, zero))?;
            end(b, entry, Terminator::Jump(Edge::new(header, [unit])))?;

            let cursor = b.params(header)?[0];
            one(b, header, Op::Store(trace, cursor, unit))?;
            let next = one(b, header, Op::WrapAdd(cursor, unit))?;
            let again = one(b, header, Op::Compare(Compare::Lt, cursor, limit))?;
            end(
                b,
                header,
                Terminator::Branch(again, Edge::new(step, []), Edge::new(done, [])),
            )?;

            let two = one(b, step, Op::Const(I64(2)))?;
            one(b, step, Op::Store(trace, next, two))?;
            let cursor = one(b, step, Op::WrapAdd(next, unit))?;
            end(b, step, Terminator::Jump(Edge::new(header, [cursor])))?;

            let three = one(b, done, Op::Const(I64(3)))?;
            one(b, done, Op::Store(trace, next, three))?;
            end(b, done, Terminator::Return(vec![]))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    let mut c = String::from("int main(void) {\n");
    for limit in [0, 1, 3, 6] {
        let mut memory = [eval::Buffer {
            element: Scalar::I64,
            cells: vec![I64(-1); 10],
        }];
        let reference = eval::execute(
            verified,
            id,
            &[EvalValue::Buffer(0), I64(limit).into()],
            &mut memory,
            Limits::default(),
        );
        assert_eq!(reference.outcome, Ok(vec![]));
        writeln!(c, "{{ int64_t trace[10]; uint64_t fail[3];").unwrap();
        writeln!(c, "for(size_t i=0;i<10;i++) trace[i]=-1;").unwrap();
        writeln!(
            c,
            "assert(tessera_fn_0((uint64_t[]){{(uintptr_t)trace,10,{limit}}},NULL,fail)==0);"
        )
        .unwrap();
        for (index, block) in reference.blocks.iter().enumerate() {
            writeln!(c, "assert(trace[{index}]=={});", block.1).unwrap();
        }
        writeln!(c, "assert(trace[{}]==-1); }}", reference.blocks.len()).unwrap();
    }
    c.push('}');
    run_object(&emit(verified, &[]).unwrap(), &[id], &c);
}

/// No address of a call buffer is held across a call or a block.
#[test]
fn stack_addresses_are_computed_where_they_are_used() {
    let mut func = Function::new();
    let mut context = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut func, &mut context);
    let mut signature = cranelift_codegen::ir::Signature::new(CallConv::SystemV);
    signature.params.push(AbiParam::new(I64));
    let signature = builder.import_signature(signature);
    let slot = StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3);
    let slot = builder.create_sized_stack_slot(slot);
    let blocks = [(); 2].map(|()| builder.create_block());
    builder.switch_to_block(blocks[0]);
    let callee = builder.ins().iconst(I64, 1);
    let address = builder.ins().stack_addr(I64, slot, 0);
    for block in blocks {
        if block != blocks[0] {
            builder.switch_to_block(block);
        }
        for _ in 0..2 {
            builder.ins().store(MemFlags::new(), callee, address, 0);
            builder.ins().call_indirect(signature, callee, &[address]);
        }
        if block == blocks[0] {
            builder.ins().jump(blocks[1], &[]);
        }
    }
    builder.ins().return_(&[]);
    builder.seal_all_blocks();
    builder.finalize();

    recompute_stack_addresses(&mut func);
    let (mut calls, mut uses) = (0, 0);
    for block in blocks {
        let mut fresh = Vec::new();
        for inst in func.layout.block_insts(block) {
            let used = func.dfg.inst_args(inst).iter();
            for value in used.filter(|&&value| value != callee) {
                assert!(fresh.contains(value), "{}", func.display());
                uses += 1;
            }
            match func.dfg.insts[inst].opcode() {
                Opcode::StackAddr => fresh = func.dfg.inst_results(inst).to_vec(),
                opcode if opcode.is_call() => {
                    fresh.clear();
                    calls += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!((calls, uses), (4, 8));
}

/// How a function uses the flag and the value of a check.
#[derive(Clone, Copy, Debug)]
enum After {
    /// Only the way that passed reads the value.
    Passed,
    /// The way that failed reads both.
    Failed,
    /// Both ways lead to one block, which reads both.
    Joined,
    /// The way that failed passes on the flag.
    Flagged,
}

#[test]
fn a_check_that_takes_its_own_branch_gives_the_same_results() {
    let ways = [After::Passed, After::Failed, After::Joined, After::Flagged];
    let mut module = Module::default();
    let mut ids = Vec::new();
    // The buffer whose length the index was compared with, if any.
    for guard in [None, Some(0), Some(1)] {
        for after in ways {
            for checked in [false, true] {
                let word = Type::I64;
                let buffer = Type::Buffer(Scalar::I64);
                let signature = Signature {
                    params: vec![buffer, buffer, word],
                    results: vec![word, Type::BOOL],
                    effects: [Effect::ReadMemory].into(),
                    can_fail: false,
                };
                let name = format!("{guard:?}{after:?}{checked}");
                let id = module.declare(name, signature).unwrap();
                module
                    .define(id, plain(), |b| {
                        let entry = b.entry();
                        let given = b.params(entry)?.to_vec();
                        let index = given[2];
                        let at = b.block(&[], plain())?;
                        let seven = one(b, entry, Op::Const(Constant::I64(7)))?;
                        let no = one(b, entry, Op::Const(Constant::Bool(false)))?;
                        // Both ways, or a failed guard, lead here.
                        let joined = matches!(after, After::Joined);
                        let join = if joined || guard.is_some() {
                            let join = b.block(&[word, Type::BOOL], plain())?;
                            let given = b.params(join)?.to_vec();
                            end(b, join, Terminator::Return(given))?;
                            Some(join)
                        } else {
                            None
                        };
                        let jump = |to, args: &[ValueId]| Edge::new(to, args.to_vec());
                        if let Some(guard) = guard {
                            let upper = b.block(&[], plain())?;
                            let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
                            let low = one(b, entry, Op::Compare(Compare::Lt, index, zero))?;
                            let outside = jump(join.unwrap(), &[seven, no]);
                            let branch = Terminator::Branch(low, outside.clone(), jump(upper, &[]));
                            end(b, entry, branch)?;
                            let len = one(b, upper, Op::Len(given[guard]))?;
                            let high = one(b, upper, Op::Compare(Compare::Ge, index, len))?;
                            end(b, upper, Terminator::Branch(high, outside, jump(at, &[])))?;
                        } else {
                            end(b, entry, Terminator::Jump(jump(at, &[])))?;
                        }
                        let op = if checked {
                            Op::Checked(Math::Add, index, seven)
                        } else {
                            Op::Load(given[0], index)
                        };
                        let [value, flag] = b.emit(at, op, plain())?[..] else {
                            unreachable!()
                        };
                        if joined {
                            let join = join.unwrap();
                            let [failed, passed] =
                                [jump(join, &[value, flag]), jump(join, &[seven, no])];
                            return end(b, at, Terminator::Branch(flag, failed, passed));
                        }
                        let good = b.block(&[], plain())?;
                        let bad = b.block(&[Type::BOOL], plain())?;
                        let known = matches!(after, After::Passed);
                        let failed = jump(bad, &[if known { no } else { flag }]);
                        let branch = Terminator::Branch(flag, failed, jump(good, &[]));
                        end(b, at, branch)?;
                        end(b, good, Terminator::Return(vec![value, flag]))?;
                        let given = b.params(bad)?[0];
                        let lost = if matches!(after, After::Failed) {
                            value
                        } else {
                            seven
                        };
                        end(b, bad, Terminator::Return(vec![lost, given]))
                    })
                    .unwrap();
                ids.push(id);
            }
        }
    }
    let verified = module.verify().unwrap();
    let mut c = String::from(
        "int main(void) {\nuint64_t a[8]={11,12,13,14,15,16,17,18}, b[8]={21,22,23,24,25,26,27,28}, out[2], fail[3];\n",
    );
    // The memory is larger than either buffer, so a missing check reads it.
    for id in &ids {
        for lengths in [[0, 0], [2, 5], [5, 2]] {
            for index in [-1, 0, 1, 2, 4, 5, 7, i64::MIN, i64::MAX, i64::MAX - 7] {
                let mut memory = [(11, lengths[0]), (21, lengths[1])].map(|(first, len)| {
                    let cells = (first..first + len).map(Constant::I64).collect();
                    let element = Scalar::I64;
                    eval::Buffer { element, cells }
                });
                let args = [
                    EvalValue::Buffer(0),
                    EvalValue::Buffer(1),
                    Constant::I64(index).into(),
                ];
                let run = eval::execute(verified, *id, &args, &mut memory, Limits::default());
                let [value, flag] = run.outcome.unwrap()[..] else {
                    unreachable!()
                };
                writeln!(
                    c,
                    "assert(tessera_fn_{}((uint64_t[]){{(uintptr_t)a,{},(uintptr_t)b,{},{}ULL}},out,fail)==0 && out[0]=={}ULL && out[1]=={});",
                    id.0, lengths[0], lengths[1], index as u64, bits(value), bits(flag)
                )
                .unwrap();
            }
        }
    }
    c.push_str("}\n");
    run_object(&emit(verified, &[]).unwrap(), &ids, &c);
}
