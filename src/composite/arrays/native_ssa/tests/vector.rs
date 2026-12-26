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

/// Expressions whose sums over pairs have terms of one sign, of both signs,
/// that cancel, and that depend on one index only.
const PAIRS: &[&str] = &[
    "(x[i] - x[j])²",
    "x[i] - x[j]",
    "x[i] × x[j]",
    "x[i] × x[i] × x[j]",
    "(x[i] - x[j]) × (x[i] + x[j])",
    "x[i] - x[i] × x[j]",
    "(x[j] - x[i]) × (x[i] - x[j])",
    "(x[i] - x[j])² × (x[i] - x[j])",
    "x[i] - x[i] + x[j]",
];

/// The `cells` that the one kernel of `f(x) ← body` writes, or its failure;
/// `None` if that takes more than `steps`.
fn run_kernel(
    body: &str,
    x: &[i64],
    count: usize,
    steps: usize,
) -> Option<Result<Vec<i64>, eval::EvalError>> {
    let program = Program::parse(&format!("f(x) ← {body}\n")).unwrap();
    let entry = program.native_array(None).unwrap();
    assert_eq!(entry.storage.len(), 1);
    let (function, contract) = entry.storage.iter().next().unwrap();
    let types = &entry.module.functions[function.0].signature.params;
    let cells = |cells: Vec<i64>| eval::Buffer {
        element: ssa::Scalar::I64,
        cells: cells.into_iter().map(Constant::I64).collect(),
    };
    let (mut memory, mut args) = (vec![], vec![]);
    let mut output = 0;
    for (ty, mode) in types.iter().zip(&contract.params) {
        if *ty == Type::I64 {
            args.push(eval::Value::from(Constant::I64(x.len() as i64)));
            continue;
        }
        args.push(eval::Value::Buffer(memory.len()));
        if *mode == Param::Read {
            memory.push(cells(x.to_vec()));
        } else {
            output = memory.len();
            memory.push(cells(vec![0; count]));
        }
    }
    let limits = eval::Limits {
        steps,
        memory_cells: x.len() + count,
    };
    let module = entry.verified().unwrap();
    let run = eval::execute(module, *function, &args, &mut memory, limits);
    match run.outcome {
        Ok(_) => {
            let value = |cell: &Constant| match cell {
                Constant::I64(value) => *value,
                _ => panic!("an integer"),
            };
            Some(Ok(memory[output].cells.iter().map(value).collect()))
        }
        Err(eval::EvalError::StepLimit) => None,
        Err(error) => Some(Err(error)),
    }
}

/// The value of `∑i,j` over `x`, or the position of the failing operation and
/// its indices.
fn sum_over_pairs(body: &str, x: &[i64], steps: usize) -> Option<Result<i64, [usize; 3]>> {
    let run = run_kernel(&format!("∑i,j ({body})"), x, 1, steps)?;
    Some(run.map(|cells| cells[0]).map_err(|error| match error {
        eval::EvalError::FailedLanes { site, lanes } => {
            [site.0, lanes[0] as usize, lanes[1] as usize]
        }
        error => panic!("{body}: {error:?}"),
    }))
}

/// The same from the reference loops.
fn reference(body: &str, x: &[i64]) -> Result<i64, [usize; 3]> {
    let program = crate::indexed::Program::parse(&format!("f(x) ← ∑i,j ({body})")).unwrap();
    program
        .reference(x)
        .map(|values| values[0])
        .map_err(|text| {
            let numbers = text.split(|c: char| !c.is_ascii_digit());
            let numbers: Vec<usize> = numbers.filter_map(|word| word.parse().ok()).collect();
            match numbers[..] {
                [i, j] => [program.reduction().operations.len(), i, j],
                [operation, i, j] => [operation, i, j],
                _ => panic!("{text}"),
            }
        })
}

#[test]
fn sums_over_pairs_match_the_reference_at_the_limits() {
    // The sum of the second row fits, but not its second partial sum.
    let returns = [2_323_790_007, 1_161_895_003, -1_161_895_003];
    let expected = reference("x[i] × x[j]", &returns);
    assert_eq!(expected, Err([3, 1, 1]));
    let found = sum_over_pairs("x[i] × x[j]", &returns, 100_000);
    assert_eq!(found, Some(expected));

    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    // Succeeding and failing runs of each expression.
    let mut seen = vec![[0; 2]; PAIRS.len()];
    for _ in 0..400 {
        for (body, seen) in PAIRS.iter().zip(&mut seen) {
            // Terms of degree 1 to 3 near 2^63, around a common offset.
            let bits = 1 + next() % 63;
            let offset = if next() % 2 == 0 {
                0
            } else {
                next() as i64 >> (next() % 64)
            };
            let x: Vec<i64> = (0..next() % 9)
                .map(|_| match next() % 24 {
                    0 => 0,
                    1 => i64::MIN,
                    2 => i64::MAX,
                    _ => offset.wrapping_add(next() as i64 >> bits),
                })
                .collect();
            let expected = reference(body, &x);
            seen[usize::from(expected.is_err())] += 1;
            let found = sum_over_pairs(body, &x, 100_000);
            assert_eq!(found, Some(expected), "{body}: {x:?}");
        }
    }
    assert!(seen.iter().flatten().all(|&count| count > 20), "{seen:?}");
}

/// Twice the input takes about twice the steps, also where the largest term
/// times the number of pairs is far beyond `i64` (bn-zmhn5).
#[test]
fn sums_over_pairs_take_linear_work() {
    let spread =
        |n: i64, top: i64| -> Vec<i64> { (0..n).map(|i| i * 7919 % n * (top / n)).collect() };
    for n in [500, 1000, 2000] {
        let square = "(x[i] - x[j])²";
        let far = spread(n, 1_000_000)
            .into_iter()
            .map(|x| x + 1_700_000_000_000);
        let mut single = vec![0; n as usize];
        single[n as usize / 2] = 3_000_000_000;
        // A sum near the limit, one that fails in a late row, values far from
        // 0, one large value, terms of both signs, and large ones that cancel
        // each other, in each row (bn-1fj42).
        let cancel = |i: i64| (3_000_000_000 - i) * if i % 2 == 0 { 1 } else { -1 };
        // The same until one of the last three rows overflows.
        let burst = |i: i64| match i {
            _ if i >= n - 4 => 3_000_000_000,
            _ => 1_000_000_000 * (1 - 2 * (i % 2)),
        };
        let inputs = [
            ("near", square, spread(n, 6_000_000_000 / n)),
            ("late", square, spread(n, 7_600_000_000 / n)),
            ("far", square, far.collect()),
            ("single", "x[i] × x[j]", single),
            ("signs", "x[i] - x[j]", spread(n, i64::MAX / n / 8)),
            ("cancel", "x[i] × x[j]", (0..n).map(cancel).collect()),
            ("burst", "x[i] × x[j]", (0..n - 1).map(burst).collect()),
        ];
        for (name, body, x) in inputs {
            let expected = reference(body, &x);
            match expected {
                Err([_, i, _]) if ["late", "burst"].contains(&name) => {
                    assert!(i as i64 > n / 2, "{n}: {i}");
                }
                _ => assert!(expected.is_ok(), "{name} {n}: {expected:?}"),
            }
            let found = sum_over_pairs(body, &x, 250 * n as usize + 2_000);
            assert_eq!(found, Some(expected), "{name}: {n}");
        }
    }
}

/// The sums of all windows, or `None` if a partial sum of one overflows.
fn sums_of_windows(k: usize, x: &[i64]) -> Option<Vec<i64>> {
    let sum = |window: &[i64]| window.iter().try_fold(0i64, |sum, &v| sum.checked_add(v));
    x.windows(k).map(sum).collect()
}

#[test]
fn window_sums_match_the_reference_at_the_limits() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    // How many windows there are.
    const LENGTHS: [u64; 4] = [0, 1, 2, 5];
    let mut seen = [0; 2];
    let mut check = |k: usize, x: &[i64]| {
        let expected = sums_of_windows(k, x);
        seen[usize::from(expected.is_none())] += 1;
        let count = (x.len() + 1).saturating_sub(k);
        let found = run_kernel(&format!("x → windowSum {k}"), x, count, 100_000).unwrap();
        match (found, expected) {
            (Ok(found), Some(expected)) => assert_eq!(found, expected, "{k}: {x:?}"),
            (Err(eval::EvalError::Failed { .. }), None) => {}
            other => panic!("{k}: {x:?}: {other:?}"),
        }
    };
    for k in 1..7 {
        for at in 0..600 {
            let bits = next() % 64;
            let cell = |_| match next() % 16 {
                0 => i64::MIN,
                1 => i64::MAX,
                _ => next() as i64 >> bits,
            };
            let x: Vec<i64> = (0..k as u64 - 1 + LENGTHS[at % 4]).map(cell).collect();
            check(k, &x);
        }
        // Sizes just below, at and above the limit, in one cell or in all.
        let part = i64::MAX / k as i64;
        for d in [-1, 0, 1] {
            for sign in [1, -1] {
                check(k, &vec![part.saturating_add(d) * sign; k + 2]);
                check(
                    k,
                    &[&[(i64::MAX - 1 + d.min(1)) * sign][..], &vec![0; k + 1]].concat(),
                );
            }
        }
    }
    assert!(seen.iter().all(|&count| count > 300), "{seen:?}");
}

/// One large value costs nothing in the windows without it, and little in
/// those with it (bn-1jhcv).
#[test]
fn window_sums_take_linear_work() {
    for n in [500, 1000, 2000] {
        let k = n / 4;
        let mut x: Vec<i64> = (0..n as i64).map(|i| i * 7919 % 2001 - 1000).collect();
        for large in [0, 1 << 60, i64::MIN + 2_000_000] {
            x[n / 2] = large;
            let expected = sums_of_windows(k, &x).unwrap();
            let body = format!("x → windowSum {k}");
            let found = run_kernel(&body, &x, n - k + 1, 120 * n + 2_000);
            assert_eq!(found, Some(Ok(expected)), "{n}: {large}");
        }
    }
}
