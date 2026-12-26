use super::{
    toolchain::{Error as ToolError, Helper, Optimization},
    *,
};
use crate::native_ssa::{
    eval::{Limits, Value, execute},
    tests::{end, nested_loops, one, plain},
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(crate) fn with_llvm(dir: &Path, module: &Module, source: &str) {
    let verified = module.verify().unwrap();
    let admitted: Vec<_> = module
        .functions
        .iter()
        .filter(|f| f.name == "fixture_helper_v1")
        .map(|f| (f.name.as_str(), &f.signature))
        .collect();
    if !admitted.is_empty() {
        assert!(emit(verified, &[]).is_err());
        assert!(emit(verified, &[("fixture_helper_v1", &Signature::default())]).is_err());
    }
    with_llvm_runtime(dir, verified, &admitted, source);
}

pub(in crate::native_ssa) fn with_llvm_runtime(
    dir: &Path,
    verified: Verified<'_>,
    admitted: &[(&str, &Signature)],
    source: &str,
) {
    with_llvm_libraries(dir, verified, admitted, source, &[]);
}

fn with_llvm_libraries(
    dir: &Path,
    verified: Verified<'_>,
    admitted: &[(&str, &Signature)],
    source: &str,
    libraries: &[&str],
) {
    let Some(helper) = Helper::for_tests() else {
        return;
    };
    let ir = dir.join("kernels.ll");
    let object = dir.join("kernels.o");
    let fixture = dir.join("fixture.c");
    let executable = dir.join("fixture");
    let text = emit(verified, admitted).unwrap();
    assert_eq!(text, emit(verified, admitted).unwrap());
    fs::write(&ir, text).unwrap();
    fs::write(&fixture, source).unwrap();
    for level in [Optimization::O0, Optimization::O3] {
        helper.compile_object(&ir, &object, level).unwrap();
        let link = Command::new("cc")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
            .arg(&fixture)
            .arg(&object)
            .arg("-o")
            .arg(&executable)
            .args(libraries)
            .output()
            .unwrap();
        assert!(
            link.status.success(),
            "{level:?}: {}",
            String::from_utf8_lossy(&link.stderr)
        );
        let output = Command::new(&executable).output().unwrap();
        assert!(
            output.status.success(),
            "{level:?}: {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn bits(value: Value) -> u64 {
    match value {
        Value::Scalar(Constant::I64(n)) => n as u64,
        Value::Scalar(Constant::F32(n)) => u64::from(n),
        Value::Scalar(Constant::F64(n)) => n,
        Value::Scalar(Constant::Bool(n)) => u64::from(n),
        Value::Buffer(_) => unreachable!(),
    }
}

#[test]
fn checked_internal_calls_transport_lane_and_results_in_both_emitters() {
    let mut module = Module::default();
    let site = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Arithmetic,
            operation: "fixture".into(),
            message: Some("synthetic checked call failure".into()),
            origin: None,
        })
        .unwrap();
    let signature = Signature {
        params: vec![Type::BOOL, Type::I64, Type::I64],
        results: vec![Type::I64, Type::I64],
        can_fail: true,
        ..Signature::default()
    };
    let leaf = module.declare("leaf", signature.clone()).unwrap();
    let inner = module.declare("inner", signature.clone()).unwrap();
    let outer = module.declare("outer", signature).unwrap();
    module
        .define(leaf, plain(), |b| {
            let entry = b.entry();
            let [fail, lane, other] = b.params(entry)?.try_into().unwrap();
            let bad = b.block(&[], plain())?;
            let good = b.block(&[], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(fail, Edge::new(bad, []), Edge::new(good, [])),
            )?;
            end(
                b,
                bad,
                Terminator::Fail {
                    site,
                    lane: Some(lane),
                },
            )?;
            end(b, good, Terminator::Return(vec![other, lane]))
        })
        .unwrap();
    for (id, callee) in [(inner, leaf), (outer, inner)] {
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let [flag, lane, other] = b.params(entry)?.try_into().unwrap();
                let args = vec![flag, lane, other];
                let call = b.block(&[], plain())?;
                let success = b.block(&[Type::I64, Type::I64], plain())?;
                let zero = one(b, entry, Op::Const(Constant::I64(0)))?;
                let skip = one(b, entry, Op::Compare(Compare::Eq, lane, zero))?;
                end(
                    b,
                    entry,
                    Terminator::Branch(
                        skip,
                        Edge::new(success, [lane, other]),
                        Edge::new(call, []),
                    ),
                )?;
                end(
                    b,
                    call,
                    Terminator::TryCall {
                        callee,
                        args,
                        success,
                        cleanup: None,
                        sites: None,
                    },
                )?;
                end(b, success, Terminator::Return(b.params(success)?.to_vec()))
            })
            .unwrap();
    }
    let verified = module.verify().unwrap();
    let run = |fail| {
        execute(
            verified,
            outer,
            &[
                Constant::Bool(fail).into(),
                Constant::I64(37).into(),
                Constant::I64(91).into(),
            ],
            &mut [],
            Limits::default(),
        )
        .outcome
    };
    assert_eq!(
        run(true),
        Err(crate::native_ssa::eval::EvalError::Failed {
            site,
            lane: Some(37)
        })
    );
    assert_eq!(
        run(false),
        Ok(vec![Constant::I64(91).into(), Constant::I64(37).into()])
    );
    let main = format!(
        "int main(void) {{\n\
           uint64_t args[] = {{1,37,91}}, out[] = {{888,999}}, failure[] = {{55,55,55}};\n\
           assert(tessera_fn_{}(args, out, failure) == 1);\n\
           assert(failure[0] == {} && failure[1] == 1 && failure[2] == 37);\n\
           assert(out[0] == 888 && out[1] == 999);\n\
           args[0] = 0; failure[0] = 55;\n\
           assert(tessera_fn_{}(args, out, failure) == 0);\n\
           assert(failure[0] == 55 && failure[1] == 1 && failure[2] == 37);\n\
           assert(out[0] == 91 && out[1] == 37);\n\
           args[0] = 1; args[1] = 0;\n\
           assert(tessera_fn_{}(args, out, failure) == 0);\n\
           assert(failure[0] == 55 && failure[1] == 1 && failure[2] == 37);\n\
           assert(out[0] == 0 && out[1] == 91);\n\
         }}\n",
        outer.0, site.0, outer.0, outer.0
    );
    let fixture = format!(
        "#include <assert.h>\n#include <stdint.h>\n\
         extern uint32_t tessera_fn_{}(const uint64_t *, uint64_t *, uint64_t *);\n\
         {main}",
        outer.0
    );
    #[cfg(feature = "native-cranelift")]
    {
        let object = crate::native_ssa::clif::emit(verified, &[]).unwrap();
        crate::native_ssa::clif::tests::run_object(&object, &[outer], &main);
    }
    with_llvm(tempfile::tempdir().unwrap().path(), &module, &fixture);

    let mut recursive = module;
    let entry = &mut recursive.functions[inner.0].body.as_mut().unwrap().blocks[1];
    let Terminator::TryCall { callee, .. } = &mut entry.exit.as_mut().unwrap().term else {
        unreachable!();
    };
    *callee = outer;
    assert_eq!(recursive.verify().unwrap_err().kind, Problem::RecursiveCall);
}

#[test]
#[cfg(feature = "native-cranelift")]
fn a_frame_larger_than_the_guard_still_faults_in_the_guard() {
    const VALUES: usize = 2_500;
    let mut module = Module::default();
    let signature = Signature {
        params: vec![Type::I64],
        results: vec![Type::I64],
        effects: [Effect::Host].into(),
        can_fail: false,
    };
    let helper = module
        .declare("fixture_helper_v1", signature.clone())
        .unwrap();
    let wide = module.declare("wide", signature).unwrap();
    module
        .define(wide, plain(), |b| {
            let entry = b.entry();
            let input = b.params(entry)?[0];
            // Each result waits on the stack until every call has returned.
            let mut waiting = Vec::new();
            for _ in 0..VALUES {
                waiting.extend(b.emit(entry, Op::Call(helper, vec![input]), plain())?);
            }
            let mut sum = input;
            for value in waiting {
                sum = one(b, entry, Op::WrapAdd(sum, value))?;
            }
            end(b, entry, Terminator::Return(vec![sum]))
        })
        .unwrap();
    let fixture = r#"
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <ucontext.h>
#include <unistd.h>
enum { BELOW = 1 << 20, GUARD = 1 << 13, STACK = 1 << 12 };
uint32_t tessera_fn_1(const uint64_t *, uint64_t *, uint64_t *);
static unsigned char *base;
static ucontext_t back, task;
uint32_t fixture_helper_v1(const uint64_t *args, uint64_t *out, uint64_t *fail) {
    (void)fail;
    out[0] = args[0] * 3;
    return 0;
}
static void fault(int number, siginfo_t *info, void *context) {
    (void)number;
    (void)context;
    unsigned char *at = info->si_addr;
    for (int i = 0; i < BELOW; i++)
        if (base[i]) _exit(2);
    _exit(at >= base + BELOW && at < base + BELOW + GUARD ? 0 : 3);
}
static void run(void) {
    uint64_t args[1] = {7}, out[1], fail[4];
    tessera_fn_1(args, out, fail);
}
int main(void) {
    int flags = MAP_PRIVATE | MAP_ANONYMOUS;
    base = mmap(NULL, BELOW + GUARD + STACK, PROT_READ | PROT_WRITE, flags, -1, 0);
    if (base == MAP_FAILED || mprotect(base + BELOW, GUARD, PROT_NONE)) return 4;
    stack_t other = {.ss_sp = malloc(1 << 16), .ss_size = 1 << 16};
    struct sigaction action = {.sa_sigaction = fault, .sa_flags = SA_SIGINFO | SA_ONSTACK};
    if (sigaltstack(&other, NULL) || sigaction(SIGSEGV, &action, NULL)) return 5;
    getcontext(&task);
    task.uc_stack.ss_sp = base + BELOW + GUARD;
    task.uc_stack.ss_size = STACK;
    task.uc_link = &back;
    makecontext(&task, run, 0);
    swapcontext(&back, &task);
    return 6; /* the frame fitted, so this proves nothing */
}
"#;
    let verified = module.verify().unwrap();
    let runtime = [("fixture_helper_v1", &module.functions[helper.0].signature)];
    let object = crate::native_ssa::clif::emit(verified, &runtime).unwrap();
    crate::native_ssa::clif::tests::run_object_with(&object, &[], fixture, &["-D_GNU_SOURCE"]);
    with_llvm(tempfile::tempdir().unwrap().path(), &module, fixture);
}

fn arithmetic(module: &mut Module, ty: Type) -> FunctionId {
    let id = module
        .declare(
            format!("arithmetic_{ty}"),
            Signature {
                params: vec![ty; 2],
                results: [ty, Type::BOOL]
                    .repeat(4)
                    .into_iter()
                    .chain([Type::BOOL; 6])
                    .collect(),
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [lhs, rhs] = *b.params(entry)? else {
                unreachable!()
            };
            let mut output = Vec::new();
            for op in [Math::Add, Math::Sub, Math::Mul, Math::Div] {
                output.extend(b.emit(entry, Op::Checked(op, lhs, rhs), plain())?);
            }
            for op in [
                Compare::Eq,
                Compare::Ne,
                Compare::Lt,
                Compare::Le,
                Compare::Gt,
                Compare::Ge,
            ] {
                output.push(one(b, entry, Op::Compare(op, lhs, rhs))?);
            }
            end(b, entry, Terminator::Return(output))
        })
        .unwrap();
    id
}

fn explicit_division(module: &mut Module) -> FunctionId {
    let site = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Arithmetic,
            operation: "divide".into(),
            message: None,
            origin: None,
        })
        .unwrap();
    let id = module
        .declare(
            "explicit_division",
            Signature {
                params: vec![Type::I64; 2],
                results: vec![Type::I64],
                can_fail: true,
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [lhs, rhs] = *b.params(entry)? else {
                unreachable!()
            };
            let pair = b.emit(entry, Op::Checked(Math::Div, lhs, rhs), plain())?;
            let fail = b.block(&[], plain())?;
            let pass = b.block(&[Type::I64], plain())?;
            end(
                b,
                entry,
                Terminator::Branch(pair[1], Edge::new(fail, []), Edge::new(pass, [pair[0]])),
            )?;
            end(b, fail, Terminator::Fail { site, lane: None })?;
            end(b, pass, Terminator::Return(b.params(pass)?.to_vec()))
        })
        .unwrap();
    id
}

fn memory_and_edges(module: &mut Module) -> FunctionId {
    let site = module
        .add_failure_site(FailureSite {
            class: crate::FailureClass::Bounds,
            operation: "index".into(),
            message: None,
            origin: None,
        })
        .unwrap();
    let buffer = Type::Buffer(Scalar::Bool);
    let id = module
        .declare(
            "memory",
            Signature {
                params: vec![buffer, buffer, Type::I64, Type::BOOL],
                results: vec![buffer, Type::I64, Type::BOOL, Type::BOOL, Type::BOOL],
                effects: [Effect::ReadMemory, Effect::WriteMemory].into(),
                can_fail: true,
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [first, second, index, cond] = *b.params(entry)? else {
                unreachable!()
            };
            let joined = b.block(&[buffer, Type::BOOL], plain())?;
            let fail = b.block(&[], plain())?;
            let pass = b.block(&[], plain())?;
            let yes = one(b, entry, Op::Const(Constant::Bool(true)))?;
            let no = one(b, entry, Op::Const(Constant::Bool(false)))?;
            let first_selected = one(b, entry, Op::Select(cond, first, second))?;
            end(
                b,
                entry,
                Terminator::Branch(
                    cond,
                    Edge::new(joined, [first_selected, yes]),
                    Edge::new(joined, [second, no]),
                ),
            )?;
            let [selected, to_store] = *b.params(joined)? else {
                unreachable!()
            };
            let before = b.emit(joined, Op::Load(selected, index), plain())?;
            let failed = one(b, joined, Op::Store(selected, index, to_store))?;
            end(
                b,
                joined,
                Terminator::Branch(failed, Edge::new(fail, []), Edge::new(pass, [])),
            )?;
            let after = b.emit(pass, Op::Load(selected, index), plain())?;
            let len = one(b, pass, Op::Len(selected))?;
            end(
                b,
                fail,
                Terminator::Fail {
                    site,
                    lane: Some(index),
                },
            )?;
            end(
                b,
                pass,
                Terminator::Return(vec![selected, len, before[0], before[1], after[0]]),
            )
        })
        .unwrap();
    id
}

fn call_wrapper(module: &mut Module) -> FunctionId {
    let signature = Signature {
        params: vec![Type::F32, Type::Buffer(Scalar::F64), Type::BOOL],
        results: vec![Type::Buffer(Scalar::F64), Type::F32, Type::BOOL],
        effects: [Effect::Host].into(),
        ..Signature::default()
    };
    let helper = module
        .declare("fixture_helper_v1", signature.clone())
        .unwrap();
    let inner = module.declare("call_external", signature.clone()).unwrap();
    let outer = module.declare("call_internal", signature).unwrap();
    for (id, callee) in [(inner, helper), (outer, inner)] {
        module
            .define(id, plain(), |b| {
                let entry = b.entry();
                let args = b.params(entry)?.to_vec();
                let result = b.emit(entry, Op::Call(callee, args), plain())?;
                end(b, entry, Terminator::Return(result))
            })
            .unwrap();
    }
    outer
}

fn floating_memory(module: &mut Module) -> FunctionId {
    let id = module
        .declare(
            "floating_memory",
            Signature {
                params: vec![
                    Type::Buffer(Scalar::F32),
                    Type::I64,
                    Type::F32,
                    Type::F32,
                    Type::F32,
                ],
                results: vec![Type::F32, Type::BOOL, Type::BOOL, Type::F32],
                effects: [Effect::ReadMemory, Effect::WriteMemory].into(),
                ..Signature::default()
            },
        )
        .unwrap();
    module
        .define(id, plain(), |b| {
            let entry = b.entry();
            let [buffer, index, a, b_input, c] = *b.params(entry)? else {
                unreachable!()
            };
            let mut output = b.emit(entry, Op::Load(buffer, index), plain())?;
            let product = b.emit(entry, Op::Checked(Math::Mul, a, b_input), plain())?;
            let sum = b.emit(entry, Op::Checked(Math::Add, product[0], c), plain())?;
            output.push(one(b, entry, Op::Store(buffer, index, sum[0]))?);
            output.push(sum[0]);
            end(b, entry, Terminator::Return(output))
        })
        .unwrap();
    id
}

fn arithmetic_cases(source: &mut String, module: Verified<'_>, id: FunctionId, cases: &[Constant]) {
    for &lhs in cases {
        for &rhs in cases {
            let args = [lhs.into(), rhs.into()];
            let expected = execute(module, id, &args, &mut [], Limits::default())
                .outcome
                .unwrap();
            writeln!(
                source,
                "{{ uint64_t arg[] = {{ {}ULL, {}ULL }}, expected[] = {{",
                bits(args[0]),
                bits(args[1])
            )
            .unwrap();
            for value in expected {
                write!(source, "{}ULL,", bits(value)).unwrap();
            }
            writeln!(
                source,
                "}}; check(tessera_fn_{}, arg, expected, 14, UINT32_C({})); }}",
                id.0,
                source.lines().count()
            )
            .unwrap();
        }
    }
}

#[test]
fn converts_signed_integers() {
    for ty in [Type::F64, Type::F32] {
        let (module, _, main) = crate::native_ssa::tests::conversion_fixture(ty);
        let source = format!(
            "#include <assert.h>\n#include <stdint.h>\nextern uint32_t tessera_fn_0(const uint64_t *, uint64_t *, uint64_t *);\n{main}"
        );
        with_llvm(tempfile::tempdir().unwrap().path(), &module, &source);
    }
}

#[test]
fn checked_f32_to_i64_matches_the_reference_at_o0_and_o3() {
    let (module, id, main) = crate::native_ssa::tests::f32_to_i64_fixture();
    let source = format!(
        "#include <assert.h>\n#include <stdint.h>\nextern uint32_t tessera_fn_{}(const uint64_t *, uint64_t *, uint64_t *);\n{main}",
        id.0
    );
    with_llvm_libraries(
        tempfile::tempdir().unwrap().path(),
        module.verify().unwrap(),
        &[],
        &source,
        &[],
    );
}

#[test]
fn checked_exp_calls_the_c_library_at_o0_and_o3() {
    let (module, id, main) = crate::native_ssa::tests::exp_fixture();
    let verified = module.verify().unwrap();
    let ir = emit(verified, &[]).unwrap();
    // A nobuiltin call keeps LLVM from folding or replacing the libcall.
    assert!(ir.contains("declare double @exp(double)"), "{ir}");
    assert!(ir.contains("call double @exp(double %v0) #0"), "{ir}");
    assert!(ir.contains("attributes #0 = { nobuiltin }"), "{ir}");
    // Modules without exp keep their previous declarations.
    assert!(
        !emit(nested_loops().verify().unwrap(), &[])
            .unwrap()
            .contains("@exp")
    );
    let source = format!(
        "#include <assert.h>\n#include <stdint.h>\nextern uint32_t tessera_fn_{}(const uint64_t *, uint64_t *, uint64_t *);\n{main}",
        id.0
    );
    with_llvm_libraries(
        tempfile::tempdir().unwrap().path(),
        verified,
        &[],
        &source,
        &["-lm"],
    );
}

#[test]
fn f32_exp_and_log_match_the_reference_at_o0_and_o3() {
    let (module, ids, main) = crate::native_ssa::tests::float_math_fixture();
    let verified = module.verify().unwrap();
    let ir = emit(verified, &[]).unwrap();
    for call in [
        "call float @expf(float %v0) #0",
        "call float @logf(float %v0) #0",
    ] {
        assert!(ir.contains(call), "{ir}");
    }
    let mut source = String::from("#include <assert.h>\n#include <stdint.h>\n");
    for id in ids {
        source.push_str(&format!(
            "extern uint32_t tessera_fn_{}(const uint64_t *, uint64_t *, uint64_t *);\n",
            id.0
        ));
    }
    source.push_str(&main);
    with_llvm_libraries(
        tempfile::tempdir().unwrap().path(),
        verified,
        &[],
        &source,
        &["-lm"],
    );
}

#[test]
fn square_root_hypot_and_sign_bit_match_the_reference_at_o0_and_o3() {
    let (module, ids, main) = crate::native_ssa::tests::real_ops_fixture();
    let verified = module.verify().unwrap();
    let ir = emit(verified, &[]).unwrap();
    assert!(ir.contains("declare double @hypot(double, double)"), "{ir}");
    assert!(ir.contains("declare double @llvm.sqrt.f64(double)"), "{ir}");
    let mut source = String::from("#include <assert.h>\n#include <stdint.h>\n");
    for id in ids {
        source.push_str(&format!(
            "extern uint32_t tessera_fn_{}(const uint64_t *, uint64_t *, uint64_t *);\n",
            id.0
        ));
    }
    source.push_str(&main);
    with_llvm_libraries(
        tempfile::tempdir().unwrap().path(),
        verified,
        &[],
        &source,
        &["-lm"],
    );
}

#[test]
fn executes_verified_ssa_at_o0_and_o3() {
    let mut module = nested_loops();
    let int = arithmetic(&mut module, Type::I64);
    let f32 = arithmetic(&mut module, Type::F32);
    let f64 = arithmetic(&mut module, Type::F64);
    let division = explicit_division(&mut module);
    let memory = memory_and_edges(&mut module);
    let floating = floating_memory(&mut module);
    let call = call_wrapper(&mut module);
    let empty = module.declare("empty", Signature::default()).unwrap();
    module
        .define(empty, plain(), |b| {
            end(b, b.entry(), Terminator::Return(vec![]))
        })
        .unwrap();
    let verified = module.verify().unwrap();

    let mut source = String::from(
        r#"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef uint32_t (*kernel)(const uint64_t *, uint64_t *, uint64_t *);

static void check(kernel fn, const uint64_t *args, const uint64_t *expected, size_t count,
                  unsigned case_id) {
    uint64_t result[15] = {0}, failure[] = {90, 91, 92};
    result[count] = UINT64_MAX;
    assert(fn(args, result, failure) == 0);
    if (memcmp(result, expected, count * sizeof(uint64_t)) != 0) {
        fprintf(stderr, "arithmetic case %u\n", case_id);
        assert(0);
    }
    assert(result[count] == UINT64_MAX);
    assert(failure[0] == 90 && failure[1] == 91 && failure[2] == 92);
}

uint32_t fixture_helper_v1(const uint64_t *args, uint64_t *result, uint64_t *failure) {
    assert(args != result && args != failure && result != failure);
    assert(args[0] == UINT64_C(0x80000000) && args[2] == 1 && args[3] == 1);
    assert(*(const double *)(uintptr_t)args[1] == 2.0);
    result[0] = args[1];
    result[1] = args[2];
    result[2] = args[0];
    result[3] = args[3];
    return 0;
}
"#,
    );
    for (id, function) in module.functions.iter().enumerate() {
        if function.body.is_some() {
            writeln!(
                source,
                "extern uint32_t tessera_fn_{id}(const uint64_t *, uint64_t *, uint64_t *);"
            )
            .unwrap();
        }
    }
    source.push_str("int main(void) {\n");
    arithmetic_cases(
        &mut source,
        verified,
        int,
        &[i64::MIN, i64::MIN + 1, -9, -1, 0, 1, 2, i64::MAX].map(Constant::I64),
    );
    arithmetic_cases(
        &mut source,
        verified,
        f32,
        &[
            -0.0,
            0.0,
            f32::from_bits(1),
            -1.0,
            1.0,
            2.0,
            16_777_216.0,
            f32::MAX,
        ]
        .map(|n| Constant::F32(n.to_bits())),
    );
    arithmetic_cases(
        &mut source,
        verified,
        f64,
        &[
            -0.0,
            0.0,
            f64::from_bits(1),
            -1.0,
            1.0,
            2.0,
            9_007_199_254_740_992.0,
            f64::MAX,
        ]
        .map(|n| Constant::F64(n.to_bits())),
    );
    writeln!(source, "#define DIV tessera_fn_{}\n#define MEM tessera_fn_{}\n#define FLOAT_MEM tessera_fn_{}\n#define CALL tessera_fn_{}\n#define EMPTY tessera_fn_{}", division.0, memory.0, floating.0, call.0, empty.0).unwrap();
    source.push_str(
        r#"
    uint64_t failure[] = {90, 91, 92, 93}, result[] = {80, 81, 82, 83, 84, 85};
    assert(EMPTY(0, 0, failure) == 0 && failure[0] == 90);
    check(tessera_fn_0, (uint64_t[]){3, 7}, (uint64_t[]){21}, 1, 0);
    assert(DIV((uint64_t[]){UINT64_C(1) << 63, UINT64_MAX}, result, failure) == 1);
    assert(failure[0] == 0 && failure[1] == 0 && failure[2] == 0 && failure[3] == 93);
    assert(result[0] == 80);
    assert(DIV((uint64_t[]){9, 0}, result, failure) == 1 && result[0] == 80);
    assert(DIV((uint64_t[]){-9ULL, 2}, result, failure) == 0 && result[0] == -4ULL);
    assert(failure[0] == 0 && failure[1] == 0 && failure[2] == 0);

    uint8_t first[] = {0, 1, 0};
    uint64_t addr = (uintptr_t)first;
    assert(MEM((uint64_t[]){addr, 2, 0, 0, 0, 1}, result, failure) == 0);
    assert(result[0] == addr && result[1] == 2 && result[2] == 2);
    assert(result[3] == 0 && result[4] == 0 && result[5] == 1 && first[0] == 1);
    unsigned char second = 1;
    // The other branch reaches the same phi block with distinct arguments.
    assert(MEM((uint64_t[]){addr, 2, (uintptr_t)&second, 1, 0, 0}, result, failure) == 0);
    assert(result[0] == (uintptr_t)&second && result[1] == 1 && result[2] == 1);
    assert(result[3] == 1 && result[4] == 0 && result[5] == 0 && second == 0);

    uint64_t empty_lanes[] = {0, UINT64_MAX, INT64_MAX, UINT64_C(1) << 63};
    for (unsigned i = 0; i < 4; ++i) {
        uint64_t lane = empty_lanes[i];
        assert(MEM((uint64_t[]){0, 0, addr, 2, lane, 1}, result, failure) == 1);
        assert(failure[0] == 1 && failure[1] == 1 && failure[2] == lane && failure[3] == 93);
        assert(result[0] == (uintptr_t)&second && result[5] == 0);
    }
    assert(MEM((uint64_t[]){addr, 2, 0, 0, 2, 1}, result, failure) == 1 && first[2] == 0);
    assert(failure[0] == 1 && failure[1] == 1 && failure[2] == 2);
    // (1 + 2^-23)^2 - (1 + 2^-22) is zero only with separate f32 rounding.
    float cells[] = {-0.0f, 17.0f};
    uint64_t a = UINT64_C(0x3f800001), c = UINT64_C(0xbf800002);
    check(FLOAT_MEM, (uint64_t[]){(uintptr_t)cells, 2, 0, a, a, c},
          (uint64_t[]){UINT64_C(0x80000000), 0, 0, 0}, 4, 0);
    uint32_t first_bits;
    memcpy(&first_bits, cells, sizeof(first_bits));
    assert(first_bits == 0 && cells[1] == 17.0f);
    check(FLOAT_MEM, (uint64_t[]){0, 0, INT64_MAX, a, a, c},
          (uint64_t[]){0, 1, 1, 0}, 4, 0);
    const double payload = 2.0;
    uint64_t ptr = (uintptr_t)&payload;
    check(CALL, (uint64_t[]){UINT64_C(0x80000000), ptr, 1, 1},
          (uint64_t[]){ptr, 1, UINT64_C(0x80000000), 1}, 4, 0);
    return 0;
}
"#,
    );
    with_llvm(tempfile::tempdir().unwrap().path(), &module, &source);
}

/// Every call in a function traps in the same block if its status is not zero,
/// before anything reads or publishes a result.
#[test]
fn a_bad_status_from_any_call_traps_before_its_result_is_used() {
    let mut module = Module::default();
    let signature = Signature {
        params: vec![Type::I64],
        results: vec![Type::I64],
        effects: [Effect::Host].into(),
        ..Signature::default()
    };
    let helper = module
        .declare("fixture_helper_v1", signature.clone())
        .unwrap();
    let twice = module.declare("twice", signature).unwrap();
    module
        .define(twice, plain(), |b| {
            let entry = b.entry();
            let first = b.params(entry)?.to_vec();
            let second = b.emit(entry, Op::Call(helper, first), plain())?;
            let result = b.emit(entry, Op::Call(helper, second), plain())?;
            end(b, entry, Terminator::Return(result))
        })
        .unwrap();
    let verified = module.verify().unwrap();
    let admitted = [("fixture_helper_v1", &module.functions[helper.0].signature)];
    let ir = emit(verified, &admitted).unwrap();
    assert_eq!(ir.matches("call void @llvm.trap()").count(), 1);
    let source = r#"
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

extern uint32_t tessera_fn_1(const uint64_t *, uint64_t *, uint64_t *);
static uint64_t bad;

uint32_t fixture_helper_v1(const uint64_t *args, uint64_t *result, uint64_t *failure) {
    (void)failure;
    result[0] = args[0] + 1;
    return args[0] == bad;
}

int main(void) {
    FILE *temporary = tmpfile();
    assert(temporary && ftruncate(fileno(temporary), 4096) == 0);
    uint64_t *shared = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED,
                            fileno(temporary), 0);
    assert(shared != MAP_FAILED);
    uint64_t args[] = {5}, failure[] = {90, 91, 92};
    // The first call, the second call, neither.
    for (bad = 5; bad < 8; bad++) {
        shared[0] = 888;
        pid_t child = fork();
        assert(child >= 0);
        if (child == 0) _exit((int)tessera_fn_1(args, shared, failure));
        int status;
        assert(waitpid(child, &status, 0) == child);
        if (bad < 7) {
            assert(WIFSIGNALED(status) && WTERMSIG(status) == SIGILL && shared[0] == 888);
        } else {
            assert(WIFEXITED(status) && WEXITSTATUS(status) == 0 && shared[0] == 7);
        }
    }
    return 0;
}
"#;
    with_llvm(tempfile::tempdir().unwrap().path(), &module, source);
}

fn script(dir: &Path, name: &str, body: &str) -> Helper {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    Helper::new(path)
}

#[test]
fn reports_a_helper_that_is_absent_fails_crashes_or_hangs() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let object = dir.join("out.o");
    let run = |helper: Helper| {
        let error = helper
            .compile_object(&dir.join("in.ll"), &object, Optimization::O3)
            .unwrap_err();
        assert!(!object.exists());
        error
    };
    let error = run(Helper::new(dir.join("missing")));
    assert!(matches!(error, ToolError::Launch { .. }));
    assert!(error.to_string().contains("missing"));
    let error = run(script(dir, "fails", "echo 'bad module' >&2; exit 7"));
    assert!(matches!(error, ToolError::Failed { .. }));
    assert!(error.to_string().contains("exit status: 7"), "{error}");
    assert!(error.to_string().contains("bad module"), "{error}");
    let error = run(script(dir, "crashes", "kill -SEGV $$"));
    assert_eq!(error.to_string(), "tessera-llvm was ended by signal 11");
    let (cpu, wall) = (Duration::from_secs(9), Duration::from_millis(200));
    let start = Instant::now();
    let error = run(script(dir, "hangs", "exec /bin/sleep 60").limits(cpu, wall));
    assert_eq!(
        error.to_string(),
        "tessera-llvm did not finish within 0.2 seconds"
    );
    assert!(start.elapsed() < Duration::from_secs(30));
}

#[test]
fn refuses_modules_that_are_malformed_invalid_or_for_another_target() {
    let Some(helper) = Helper::for_tests() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let ir = dir.join("bad.ll");
    let object = dir.join("bad.o");
    for (input, expected) in [
        (
            "not an LLVM module".to_string(),
            "expected top-level entity",
        ),
        (
            "target triple = \"aarch64-unknown-linux-gnu\"\ndefine void @f() { ret void }".into(),
            "the module is for target 'aarch64-unknown-linux-gnu'",
        ),
        (
            format!(
                "target datalayout = \"{DATA_LAYOUT}\"\ntarget triple = \"{TARGET}\"\ndefine i64 @f(i1 %flag) {{
            entry: br i1 %flag, label %yes, label %join
            yes: %v = add i64 1, 2\n br label %join
            join: ret i64 %v
        }}"
            ),
            "does not dominate",
        ),
        (
            format!("target triple = \"{TARGET}\"\ndefine void @f() {{ ret void }}"),
            "the module has data layout",
        ),
    ] {
        fs::write(&ir, input).unwrap();
        let error = helper
            .compile_object(&ir, &object, Optimization::O0)
            .unwrap_err();
        assert!(matches!(error, ToolError::Failed { .. }));
        assert!(error.to_string().contains(expected), "{error}");
        assert!(!object.exists());
    }

    let mut module = Module::default();
    module
        .declare("tessera_fn_0", Signature::default())
        .unwrap();
    let error = emit(module.verify().unwrap(), &[]).unwrap_err();
    assert_eq!(error, InvalidExternalSymbol("tessera_fn_0".into()));
}

/// LLVM may give the stack of a slot to another call outside of its markers. A
/// use there would be undefined, and would often still work.
#[test]
fn slots_of_calls_are_only_used_between_their_markers() {
    use std::collections::BTreeSet;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    let source = "total(ts: Seq Int) → Int ← match ts
  [] → 0
  [x, ..rest] → x + total(rest)
main(ts: Seq String, ns: Seq Int, k: Int) → (String, Seq Int, Int) ←
  a ← f\"{ts[k]}{k}\"
  b ← f\"{a}{a}{total(ns)}\"
  (f\"{b}{a}\", map(n ↦ n + total([n, ..ns]), ns), length(toRunes(b)))\n";
    std::fs::write(&path, source).unwrap();
    let linked = crate::modules::Project::load(&path)
        .unwrap()
        .link()
        .unwrap();
    let ir = linked
        .with_native_ssa_launcher(|module, _, _| {
            emit(module, &crate::native_ssa::launcher::flat::admitted(module)).unwrap()
        })
        .unwrap();
    let marker = |line: &str, what: &str| {
        let slot = line
            .split_once(&format!("@llvm.lifetime.{what}.p0(ptr "))?
            .1;
        slot.strip_suffix(')').map(str::to_owned)
    };
    let (mut ended, mut checked) = (0, 0);
    for function in ir.split("\ndefine ").skip(1) {
        let lines: Vec<_> = function.lines().collect();
        let slots: BTreeSet<_> = lines
            .iter()
            .filter_map(|line| line.trim().split_once(" = alloca ").map(|(slot, _)| slot))
            .filter(|slot| *slot != "%no.failure")
            .collect();
        let named = |line: &str| -> Vec<String> {
            let words = line.split(|c: char| !(c.is_alphanumeric() || "%._".contains(c)));
            let words = words.filter(|word| slots.contains(word));
            words.map(str::to_owned).collect()
        };
        let mut started = BTreeSet::new();
        let mut dead = BTreeSet::new();
        for line in &lines {
            if line.ends_with(':') {
                // Another block. A slot can be live there again in a loop.
                dead.clear();
            } else if line.contains(" = alloca ") {
            } else if let Some(slot) = marker(line, "start") {
                dead.remove(&slot);
                started.insert(slot);
            } else if let Some(slot) = marker(line, "end") {
                assert!(started.contains(&slot), "{line}");
                assert!(dead.insert(slot), "{line}");
                ended += 1;
            } else {
                for slot in named(line) {
                    // The text has every start before the uses that follow it.
                    assert!(started.contains(&slot), "before its start: {line}");
                    assert!(!dead.contains(&slot), "after its end: {line}");
                    checked += 1;
                }
            }
        }
        assert_eq!(started.len(), slots.len(), "a slot without markers");
    }
    assert!(ended > 40 && checked > 100, "{ended} {checked}");
}
