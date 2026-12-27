//! Frozen inputs from performance/native-ir/check.py (Python Random seed 734).
//! On the native object target, the text rows run against the UTF-8 runtime.
use super::*;
use crate::modules::Project;
use serde_json::Value as Json;

const NEW: &str = "calc(z) : Matrix Int 1 t → Int\n  ← sum ((z + 11) × (z - 7) + z²)\n";

fn source(name: &str) -> &'static str {
    match name {
        "sum" => include_str!("../../../../../tests/fixtures/backends/sum-int.tes"),
        "squares" => include_str!("../../../../../performance/backends/squares.tes"),
        "energy" => include_str!("../../../../../tests/fixtures/backends/f64.tes"),
        "filter" => include_str!("../../../../../performance/native-ir/fixtures/filter.tes"),
        "fused" => include_str!("../../../../../performance/native-ir/fixtures/fused.tes"),
        "branch" => include_str!("../../../../../performance/native-ir/fixtures/branch.tes"),
        "nested" => include_str!("../../../../../performance/native-ir/fixtures/nested.tes"),
        "dot" => include_str!("../../../../../performance/native-ir/fixtures/dot.tes"),
        "broadcast" => include_str!("../../../../../performance/native-ir/fixtures/broadcast.tes"),
        "matmul" => MATMUL,
        "mat-sum" => include_str!("../../../../../performance/native-ir/fixtures/mat-sum.tes"),
        "new" => NEW,
        _ => panic!("unknown trial fixture {name}"),
    }
}

fn load(name: &str) -> Program {
    if name == "matmul" {
        return Program::parse(source(name)).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("entry.tes");
    std::fs::write(&file, source(name)).unwrap();
    Project::load(&file)
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .link()
        .unwrap()
        .composite_program()
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn compare_ranked<T: Element + Copy>(
    program: &Program,
    xs: &[T],
    dims: &str,
    encode: impl Fn(T) -> Constant + Copy,
) -> Result<(), String> {
    let plan = program.arrays.as_ref().unwrap();
    let crate::products::Layout::Leaf(result) = plan.result_layout else {
        unreachable!()
    };
    let actual = run(
        &program.native_array(None).map_err(|e| e.to_string())?,
        &xs.iter().copied().map(encode).collect::<Vec<_>>(),
        dims,
        &mut vec![],
    );
    let expected = plan
        .execute_slots(xs, dims, false, false, &mut ())
        .map(|(slots, _)| {
            let tensor = &slots[result];
            let value = if tensor.shape.is_empty() {
                Value::Scalar(encode(tensor.values().next().unwrap()))
            } else {
                Value::Dense(tensor.values().map(encode).collect())
            };
            (value, tensor.shape.clone())
        });
    let expected = on_words(plan, expected);
    if actual == expected {
        Ok(())
    } else {
        Err(format!("interpreter: {expected:?}\nSSA: {actual:?}"))
    }
}

fn scalar(name: &str, xs: &[i64]) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("entry.tes");
    std::fs::write(&file, source(name)).unwrap();
    let linked = Project::load(&file).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let input = xs
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let expected = plan
        .scalar_plan()
        .run_ordered(&input, false, None, true, false)
        .map_err(|e| linked.execution_failure(e));
    let actual = linked
        .with_native_ssa(|module, id| {
            let args = xs
                .iter()
                .map(|&n| eval::Value::from(Constant::I64(n)))
                .collect::<Vec<_>>();
            match eval::execute(module, id, &args, &mut [], eval::Limits::default()).outcome {
                Ok(result) => {
                    let [eval::Value::Scalar(Constant::I64(n))] = result.as_slice() else {
                        panic!("{result:?}")
                    };
                    Ok((format!("⟨result: {n}⟩"), vec![]))
                }
                Err(eval::EvalError::Failed { site, lane: None }) => {
                    Err(module.static_failure(site).unwrap())
                }
                other => panic!("{other:?}"),
            }
        })
        .unwrap();
    match (&actual, &expected) {
        // The reference goes on where the code stops at its limit.
        (Err(failure), Ok(_)) if stopped(failure) => {
            assert!(xs.iter().any(|x| x.unsigned_abs() > 1 << 31), "{input}");
        }
        _ => assert_eq!(actual, expected, "{name} {input}"),
    }
}

fn filter(xs: &[i64]) {
    let program = load("filter");
    let actual = run(
        &program.native_array(None).unwrap(),
        &xs.iter().copied().map(Constant::I64).collect::<Vec<_>>(),
        "",
        &mut vec![],
    );
    let expected = program
        .graph
        .run_with_failure(xs.to_vec(), false, ToString::to_string)
        .map(|output| output.fields[0].1.clone());
    match (actual, expected) {
        (Ok((Value::Scalar(value), shape)), Ok(expected)) => {
            assert!(shape.is_empty());
            let Constant::I64(value) = value else {
                panic!("{value:?}")
            };
            assert_eq!(value.to_string(), expected);
        }
        (Err(a), Err(b)) => assert_eq!(a, b),
        // The numbers of a filter are inputs, so the sum itself is too large.
        (Err(a), Ok(sum)) if stopped(&a) => assert!(sum.parse::<i64>().is_err(), "{sum}"),
        (a, b) => panic!("SSA {a:?}; interpreter {b:?}"),
    }
}

#[test]
fn original_trial_rows_are_accounted_for() {
    let rows: Vec<Json> = serde_json::from_str(include_str!("trial_inputs.json")).unwrap();
    let mut numeric = 0;
    let mut text_rows = Vec::new();
    for (row, case) in rows.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        let dims = case["dims"].as_str().unwrap();
        if name == "text" {
            let input = case["input"].as_str().unwrap();
            text_rows.push(serde_json::json!([input]));
            continue;
        }
        let input = case["input"].as_array().unwrap();
        if matches!(name, "energy" | "dot") {
            let xs = input
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect::<Vec<_>>();
            let program = load(name);
            compare_ranked(&program, &xs, dims, |n| Constant::F64(n.to_bits()))
                .unwrap_or_else(|e| panic!("row {row} {name} {dims} {xs:?}: {e}"));
        } else {
            let xs = input
                .iter()
                .map(|v| v.as_i64().unwrap())
                .collect::<Vec<_>>();
            match name {
                "branch" | "nested" => scalar(name, &xs),
                "filter" => filter(&xs),
                _ => {
                    let program = load(name);
                    compare_ranked(&program, &xs, dims, Constant::I64)
                        .unwrap_or_else(|e| panic!("row {row} {name} {dims} {xs:?}: {e}"));
                }
            }
        }
        numeric += 1;
    }
    assert_eq!((numeric, text_rows.len()), (302, 8));
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu",
        target_pointer_width = "64"
    ))]
    crate::composite::scalars::native_ssa::text::tests::compare_int_results(
        include_str!("../../../../../performance/native-ir/fixtures/text.tes"),
        &text_rows,
    );
}

/// Deterministic value reduction, retaining only candidates that reproduce
/// the discrepancy. The caller prints the seed, program and reduced input.
fn reduce(mut xs: Vec<i64>, mut fails: impl FnMut(&[i64]) -> bool) -> Vec<i64> {
    assert!(fails(&xs));
    for i in 0..xs.len() {
        let old = xs[i];
        for candidate in [0, 1, -1] {
            if candidate == old {
                continue;
            }
            xs[i] = candidate;
            if fails(&xs) {
                break;
            }
            xs[i] = old;
        }
    }
    xs
}

#[test]
fn seeded_compositions_and_reducer() {
    assert_eq!(
        reduce(vec![9, 8, 7], |xs| xs[0] != 0 && xs[2] != 0),
        [1, 0, 1]
    );
    for seed in 0..64u64 {
        let mut state = seed;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 32) as i32 as i64 % 101
        };
        let a = next();
        let b = next();
        let expr = match seed % 4 {
            0 => format!("(x + {a}) × (x - {b}) + x²"),
            1 => format!("(x - {a}) × (x + {b})"),
            2 => format!("x² - (x + {a}) + {b}"),
            _ => format!("(x + {a}) × (x + {b}) - x"),
        };
        let source = format!("f : Matrix Int 1 n → Int\nf(x) ← sum ({expr})\n");
        let program = Program::parse(&source).unwrap();
        let mut xs = (0..7).map(|_| next()).collect::<Vec<_>>();
        if seed % 8 == 0 {
            xs[seed as usize % 7] = i64::MAX;
        }
        if let Err(error) = compare_ranked(&program, &xs, "n=7", Constant::I64) {
            let reduced = reduce(xs, |candidate| {
                compare_ranked(&program, candidate, "n=7", Constant::I64).is_err()
            });
            panic!("seed {seed}\n{source}\nreduced input {reduced:?}\n{error}");
        }
    }
}
