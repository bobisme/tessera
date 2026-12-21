use super::*;
use crate::native_ssa::{clif, llvm, scalar_replay};
use std::fmt::Write;

fn fixture(
    original: Verified<'_>,
    original_id: FunctionId,
    module: Verified<'_>,
    id: FunctionId,
    rows: Vec<(String, eval::Execution)>,
) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let symbol = format!("tessera_fn_{}", id.0);
    let reference = format!("tessera_fn_{}", original_id.0);
    let mut c = format!(
        "#include <stdint.h>\n#include <assert.h>\n\
         extern uint32_t {symbol}(const uint64_t *, uint64_t *, uint64_t *);\n\
         extern uint32_t {reference}(const uint64_t *, uint64_t *, uint64_t *);\n\
         int main(void) {{\n"
    );
    assert_eq!(module.failure_sites, original.failure_sites);
    for (args, execution) in rows {
        let (status, wanted, failure) = match execution.outcome {
            Ok(values) => {
                let [Value::Scalar(Constant::I64(value))] = values.as_slice() else {
                    panic!("{values:?}");
                };
                (0, *value as u64, [91, 92, 93])
            }
            Err(EvalError::Failed { site, lane }) => (
                1,
                90,
                [
                    site.0 as u64,
                    u64::from(lane.is_some()),
                    lane.unwrap_or(0) as u64,
                ],
            ),
            other => panic!("{other:?}"),
        };
        writeln!(c, "{{ {args}").unwrap();
        for entry in [&reference, &symbol] {
            writeln!(c, "{{ uint64_t out[]={{90,94}}, failure[]={{91,92,93,95}}; \
                assert({entry}(args,out,failure)=={status}); assert(out[0]=={wanted}ULL && out[1]==94); \
                assert(failure[0]=={}ULL && failure[1]=={}ULL && failure[2]=={}ULL && failure[3]==95); }}",
                failure[0], failure[1], failure[2]).unwrap();
        }
        c.push_str("}\n");
    }
    c.push_str("return 0; }\n");
    fs::write(path.join("fixture.c"), c).unwrap();
    fs::write(path.join("clif.o"), clif::emit(module, &[]).unwrap()).unwrap();
    scalar_replay::run(path, "clif.o");
    let clang = match llvm::toolchain::Clang::discover() {
        Ok(clang) => clang,
        Err(llvm::toolchain::Error::Launch { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            eprintln!("skipping LLVM execution: clang-23 unavailable");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let ir = path.join("kernel.ll");
    fs::write(&ir, llvm::emit(module, &[]).unwrap()).unwrap();
    for level in [
        llvm::toolchain::Optimization::O0,
        llvm::toolchain::Optimization::O3,
    ] {
        clang
            .compile_object(&ir, &path.join("llvm.o"), level)
            .unwrap();
        scalar_replay::run(path, "llvm.o");
    }
}

#[test]
fn real_scalar_interval_and_prefix_guards_execute_through_both_emitters() {
    linked(SCALAR)
        .with_native_ssa(|original, id| {
            let (guarded, entry) = add_entry(original, id, &SCALAR_GUARDS, 100_000).unwrap();
            let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
            let rows = SCALAR_CASES
                .iter()
                .map(|&(x, y)| {
                    let args = format!("uint64_t args[]={{{}ULL,{}ULL}};", x as u64, y as u64);
                    (
                        args,
                        eval::execute(
                            original,
                            id,
                            &[int(x), int(y)],
                            &mut [],
                            EvalLimits::default(),
                        ),
                    )
                })
                .collect();
            fixture(original, id, candidate.verified().unwrap(), entry, rows);
        })
        .unwrap();

    let (original, id) = prefix();
    let original = original.verify().unwrap();
    let (guarded, entry) = add_entry(
        original,
        id,
        &[Guard::Length {
            parameter: 0,
            low: 0,
            high: 3,
        }],
        100_000,
    )
    .unwrap();
    let candidate = eliminate_entry(guarded.verify().unwrap(), entry, Limits::default());
    let rows = PREFIX_CASES
        .iter()
        .map(|input| {
            let args = if input.is_empty() {
                "uint64_t args[]={0,0};".into()
            } else {
                let list = input
                    .iter()
                    .map(|&v| format!("{}ULL", v as u64))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "uint64_t input[]={{{list}}}; uint64_t args[]={{(uintptr_t)input,{}}};",
                    input.len()
                )
            };
            (args, run_prefix(original, id, input))
        })
        .collect();
    fixture(original, id, candidate.verified().unwrap(), entry, rows);
}
