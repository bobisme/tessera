//! Differential replay from typed source through the linked native entry.
use super::{Constant, clif, eval, llvm};
use crate::modules::Project;
use std::{fmt::Write, fs, process::Command};

fn raw(value: Constant) -> String {
    match value {
        Constant::I64(n) => n.to_string(),
        Constant::F32(n) => f32::from_bits(n).to_string(),
        Constant::F64(n) => f64::from_bits(n).to_string(),
        Constant::Bool(n) => n.to_string(),
    }
}

fn bits(value: Constant) -> u64 {
    match value {
        Constant::I64(n) => n as u64,
        Constant::F32(n) => n.into(),
        Constant::F64(n) => n,
        Constant::Bool(n) => n.into(),
    }
}

fn replay(source: &str, cases: &[Vec<Constant>]) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    linked.with_native_ssa(|module, id| {
        let mut c = format!("#include <stdint.h>\n#include <assert.h>\nextern uint32_t tessera_fn_{}(const uint64_t *, uint64_t *, uint64_t *);\nint main(void) {{\n", id.0);
        for (index, args) in cases.iter().enumerate() {
            let input = args.iter().copied().map(raw).collect::<Vec<_>>().join(" ");
            let reference = plan.scalar_plan().run_ordered(&input, false, None, true, false)
                .map_err(|failure| linked.execution_failure(failure));
            let values = args.iter().copied().map(eval::Value::from).collect::<Vec<_>>();
            let outcome = eval::execute(module, id, &values, &mut [], eval::Limits::default()).outcome;
            let (status, result, failure) = match outcome {
                Ok(values) => {
                    let [eval::Value::Scalar(value)] = values.as_slice() else { panic!("{values:?}") };
                    assert_eq!(reference, Ok((format!("⟨result: {}⟩", raw(*value)), vec![])), "{source} {input}");
                    (0, bits(*value), [90, 91, 92])
                }
                Err(eval::EvalError::Failed { site, lane: None }) => {
                    let diagnostic = module.static_failure(site).unwrap();
                    assert_eq!(reference, Err(diagnostic), "{source} {input}");
                    (1, 80, [site.0 as u64, 0, 0])
                }
                other => panic!("{source} {input}: {other:?}"),
            };
            write!(c, "{{ uint64_t args[]={{").unwrap();
            for arg in args { write!(c, "{}ULL,", bits(*arg)).unwrap(); }
            writeln!(c, "}}; uint64_t out[]={{80,81}}, fail[]={{90,91,92,93}}; assert(tessera_fn_{}(args,out,fail)=={}); assert(out[0]=={}ULL && out[1]==81 && fail[0]=={}ULL && fail[1]=={}ULL && fail[2]=={}ULL && fail[3]==93); }} /* case {} */", id.0, status, result, failure[0], failure[1], failure[2], index).unwrap();
        }
        c.push_str("return 0; }\n");
        fs::write(dir.path().join("fixture.c"), c).unwrap();
        let clif_obj = clif::emit(module, &[]).unwrap();
        fs::write(dir.path().join("clif.o"), clif_obj).unwrap();
        run(dir.path(), "clif.o");
        match llvm::toolchain::Clang::discover() {
            Ok(clang) => {
                fs::write(dir.path().join("kernel.ll"), llvm::emit(module, &[]).unwrap()).unwrap();
                for level in [llvm::toolchain::Optimization::O0, llvm::toolchain::Optimization::O3] {
                    clang.compile_object(&dir.path().join("kernel.ll"), &dir.path().join("llvm.o"), level).unwrap();
                    run(dir.path(), "llvm.o");
                }
            }
            Err(llvm::toolchain::Error::Launch { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => eprintln!("skipping LLVM replay: clang-23 unavailable"),
            Err(error) => panic!("{error}"),
        }
    }).unwrap();
}

pub(super) fn run(dir: &std::path::Path, object: &str) {
    let output = Command::new("cc")
        .current_dir(dir)
        .args(["-std=c11", "-Werror", "fixture.c", object, "-o", "fixture"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{object}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = Command::new(dir.join("fixture")).output().unwrap();
    assert!(
        output.status.success(),
        "{object}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn scalar_source_replay() {
    use Constant::{F32, F64, I64 as I};
    let ints = [
        i64::MIN,
        i64::MIN + 1,
        -3,
        -1,
        0,
        1,
        2,
        i64::MAX - 1,
        i64::MAX,
    ];
    let pairs = ints
        .iter()
        .flat_map(|&a| ints.iter().map(move |&b| vec![I(a), I(b)]))
        .collect::<Vec<_>>();
    for expr in ["x + y", "x - y", "x * y", "quotient(x, y)"] {
        replay(&format!("f(x, y) : Int × Int → Int ← {expr}\n"), &pairs);
    }
    let unary = ints.iter().map(|&n| vec![I(n)]).collect::<Vec<_>>();
    replay(
        "f(x) : Int → Int ← if x < 0 then (if quotient(1, x + 1) = 0 then 8 else 9) else x\n",
        &unary,
    );
    replay(
        "f(n) : Int → Bool ← n < 0 or (n > 0 and 1 < n <= 2 != quotient(n, n - 3))\n",
        &unary,
    );
    replay("f(x) : Int → Real ← x → toReal\n", &unary);
    let f64s = [-0.0, 0.0, -1.0, 0.5, 1.0, 2.0, f64::MAX];
    let doubles = f64s
        .iter()
        .flat_map(|&a| {
            f64s.iter()
                .map(move |&b| vec![F64(a.to_bits()), F64(b.to_bits())])
        })
        .collect::<Vec<_>>();
    replay("f(x, y) : Real × Real → Real ← x / y\n", &doubles);
    let f32s = [-0.0f32, 0.0, 1.0, 16_777_216.0, f32::MAX];
    let singles = f32s
        .iter()
        .flat_map(|&a| {
            f32s.iter()
                .map(move |&b| vec![F32(a.to_bits()), F32(b.to_bits())])
        })
        .collect::<Vec<_>>();
    replay("f(x, y) : F32 × F32 → F32 ← -(x + y)\n", &singles);
    replay(
        "f(x) : Real → Real ← x + 3\n",
        &[vec![F64(2.5f64.to_bits())], vec![F64((-0.0f64).to_bits())]],
    );
}

#[test]
fn malformed_inputs_are_rejected_before_private_abi() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, "f(x) : Real → Real ← x + 3\n").unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    for input in ["", "not-a-number", "inf", "NaN", "1 2"] {
        assert!(
            plan.scalar_plan()
                .run_ordered(input, false, None, true, false)
                .is_err(),
            "{input:?}"
        );
    }
    // The object ABI admits typed finite words only; it does not parse or
    // validate launcher input. Verify the SSA evaluator's matching boundary.
    linked
        .with_native_ssa(|module, id| {
            for value in [f64::INFINITY, f64::NAN] {
                let execution = eval::execute(
                    module,
                    id,
                    &[Constant::F64(value.to_bits()).into()],
                    &mut [],
                    eval::Limits::default(),
                );
                assert!(execution.blocks.is_empty());
                assert!(matches!(
                    execution.outcome,
                    Err(eval::EvalError::ArgumentType { index: 0, .. })
                ));
            }
        })
        .unwrap();
}
