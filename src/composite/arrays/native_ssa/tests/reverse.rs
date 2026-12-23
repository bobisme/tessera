//! Reverse passes against the interpreter, and corrupted ones against the
//! storage verifier.
use super::*;
use ssa::storage::Param;
use ssa::{Op, Terminator, Type};

/// Objectives over `x : m n`, `y : n p` and `z : m n`, and the input to
/// differentiate. Together they use every native reverse rule.
const REVERSE: &[(&str, char)] = &[
    ("(x @ y)²", 'x'),
    ("(x @ y)²", 'y'),
    ("(x @ (x → transpose))²", 'x'),
    ("((x @ y) → exp) + 1", 'y'),
    ("(x → sqrt) × z", 'x'),
    ("((x → transpose)² + 1 → sqrt) / (z → transpose)", 'x'),
    ("(x² → sqrt → sqrt) + (x² → sqrt) × 1e30", 'x'),
    ("x / z - z", 'z'),
    ("x / z / x", 'x'),
    ("(x + (z → sumAxis 0))²", 'z'),
    ("(x - (z → sumAxis 0)) × x", 'z'),
    ("(sum x) × z / (sum z)", 'z'),
    ("(x → transpose → abs → sumAxis 0) × (z → sumAxis 1)", 'x'),
    ("(x → flatten) × (x → flatten)", 'x'),
    ("(x → softmax 1) × z", 'x'),
    ("(x → softmax 0)²", 'x'),
    ("(x → layerNorm 1) × x", 'x'),
    ("(x → layerNorm 1) × z + x × z", 'x'),
    ("(x → layerNorm 0) × z", 'x'),
    ("einsum[ij,jk→ik](x,y)²", 'y'),
    ("einsum[ij,ij→j](x,x)²", 'x'),
    ("einsum[ij,ik→kj](x,x) × einsum[ij,ik→jk](x,z)", 'x'),
    // The two contributions of a tied quotient differ, so their order shows.
    ("x / x + x × z", 'x'),
    ("einsum[ii→i](x @ (z → transpose))", 'z'),
    ("einsum[ij→ji](x)²", 'x'),
    ("einsum[ij→](x) × x", 'x'),
    ("attention(x,z,z)²", 'x'),
    ("attention(x,z,x)²", 'z'),
    ("attention(z,z,x)²", 'x'),
    ("attention(x,x,x)²", 'x'),
];

/// Rows of scores with labels, and square matrices, which exist only for F32.
#[test]
fn f32_probability_kernels_match_the_oracle() {
    const POOLS: &[&[f32]] = &[
        &[1., -2., 3., 0.5, -0.25, 7., 1.5],
        &[-0.0, 0.0, 1.],
        &[5.],
        // Weights that vanish, and differences that overflow.
        &[0., -87., -103.5, -104., -200.],
        &[f32::MAX, 1., f32::MIN, 0.],
        &[1e38, -3e38, 2e38, 1e-45],
    ];
    const LABELS: &[&[f32]] = &[&[0., 1.], &[1., -0.0], &[2., 0.], &[0., 0.5], &[-1., 1e30]];
    let encode = |x: f32| Constant::F32(x.to_bits());
    let mut seen = [0; 4];
    let mut check = |source: &str, cells: &[f32], dims: &str| {
        let kind = match ranked(source, cells, dims, encode).0 {
            Ok(_) => 0,
            Err(failure) if failure.message.contains("invalid token ID") => 1,
            Err(failure) if failure.message.contains("non-finite cross entropy") => 2,
            Err(_) => 3,
        };
        seen[kind] += 1;
    };
    let cycle = |pool: &[f32], count: usize| -> Vec<f32> {
        pool.iter().copied().cycle().take(count).collect()
    };
    for body in [
        "crossEntropy(x,t)",
        "grad(sum (crossEntropy(x,t)),x)",
        "grad(sum (crossEntropy(x,t) × crossEntropy(x × 1e19,t)),x)",
    ] {
        let result = if body.contains("grad") {
            "Matrix F32 m n"
        } else {
            "Vec F32 m"
        };
        let source = format!("f : Matrix F32 m n × Vec F32 m → {result}\nf(x,t) ← {body}\n");
        for [m, n] in [[2, 3], [1, 1], [3, 2], [0, 2], [2, 0], [0, 0]] {
            for pool in POOLS {
                for labels in LABELS {
                    let cells = [cycle(pool, m * n), cycle(labels, m)].concat();
                    check(&source, &cells, &format!("m={m},n={n}"));
                }
            }
        }
    }
    for body in [
        "causalSoftmax(x)",
        "grad(sum (causalSoftmax(x) × z),x)",
        "grad(sum (causalSoftmax(x)² × x),x)",
    ] {
        for shape in ["Matrix F32 n n", "Array F32 [b,n,n]"] {
            let source = format!("f : {shape} × {shape} → {shape}\nf(x,z) ← {body}\n");
            for [b, n] in [[1, 3], [1, 1], [2, 4], [1, 0], [0, 2]] {
                let (dims, count) = match shape.contains('b') {
                    true => (format!("b={b},n={n}"), b * n * n),
                    false => (format!("n={n}"), n * n),
                };
                for pool in POOLS {
                    for factor in POOLS {
                        let cells = [cycle(pool, count), cycle(factor, count)].concat();
                        check(&source, &cells, &dims);
                    }
                }
            }
        }
    }
    assert!(seen.iter().all(|&count| count > 5), "{seen:?}");
}

/// Repeated tokens add to one row in token order, also when the table is used
/// again later, and a sum that overflows stops there.
#[test]
fn embedding_gradients_match_the_oracle() {
    const WEIGHTS: &[&[f32]] = &[
        &[0.1, -0.7, 1e-3, 3.3],
        // The order of these sums shows in the last bits, or overflows.
        &[1e8, 1., -1e8, 0.3, 7.],
        &[3e38, 3e38, -3e38],
        &[-0.0],
    ];
    const TOKENS: &[&[f32]] = &[&[1., 0.], &[0.], &[1., 1., 0., 1., -0.0], &[0., 2.], &[0.5]];
    let encode = |x: f32| Constant::F32(x.to_bits());
    let cycle = |pool: &[f32], count: usize| -> Vec<f32> {
        pool.iter().copied().cycle().take(count).collect()
    };
    let (mut good, mut bad, mut large) = (0, 0, 0);
    for body in [
        "grad(sum (embedding(e,t) × w),e)",
        "grad(sum (embedding(e,t)² × w),e)",
        "grad(sum ((embedding(e,t) × w) @ (e → transpose)),e)",
        "grad(sum (embedding(e × 2.0,t) × w) + sum (embedding(e,t) × w),e)",
    ] {
        let source = format!(
            "f : Matrix F32 v d × Vec F32 n × Matrix F32 n d → Matrix F32 v d\nf(e,t,w) ← {body}\n"
        );
        for [v, d, n] in [
            [2, 2, 5],
            [2, 1, 3],
            [3, 2, 0],
            [2, 0, 3],
            [0, 2, 0],
            [0, 2, 1],
        ] {
            for weights in WEIGHTS {
                for tokens in TOKENS {
                    let cells = [
                        cycle(&[0.05, -0.125, 0.3], v * d),
                        cycle(tokens, n),
                        cycle(weights, n * d),
                    ];
                    let dims = format!("v={v},d={d},n={n}");
                    match ranked(&source, &cells.concat(), &dims, encode).0 {
                        Ok(_) => good += 1,
                        Err(error) if error.message.contains("invalid token ID") => bad += 1,
                        Err(error) if error.message.contains("non-finite gradient") => large += 1,
                        Err(_) => (),
                    }
                }
            }
        }
    }
    assert!(good > 50 && bad > 50 && large > 3, "{good} {bad} {large}");
}

fn source((body, target): (&str, char), real: &str) -> String {
    let result = if target == 'y' { "n p" } else { "m n" };
    format!(
        "f : Matrix {real} m n × Matrix {real} n p × Matrix {real} m n → Matrix {real} {result}\n\
         f(x,y,z) ← grad(sum ({body}),{target})\n"
    )
}

#[test]
fn reverse_kernels_match_the_oracle_on_values_and_failures() {
    const POOLS: &[&[f64]] = &[
        &[1., -2., 3., 0.5, -0.25, 7., 1.5, -3., 0.125],
        &[1., -2., 3., 0.5, -0.25],
        &[-0.0, 0.0, 1., -1., 2.],
        &[1e200, -1e200, 1e-300, 3., 1e154],
        &[1e19, -1e19, 1., 1e-38, 3e-45],
        &[f64::MAX, 1., -f64::MAX],
        &[f64::from_bits(1), 2., -f64::from_bits(1)],
        &[5.],
        // Finite losses whose derivatives overflow or cancel badly.
        &[1e-170, -1e-165, 1e-160],
        &[1e-30, 1e-25, -1e-28, 1e-39],
        &[1e-3, 1.7e308, 2., -1.7e308, 0.5],
        &[1.7e308, 1e-3, -1.7e308, 1e-5, 0.25, 1e-4, 1e-9],
    ];
    let shapes = [
        [2, 3, 2],
        [1, 1, 1],
        [1, 4, 1],
        [3, 1, 2],
        [2, 2, 2],
        [0, 2, 3],
        [3, 0, 2],
        [2, 1, 0],
    ];
    let mut outcomes = [0; 2];
    let mut backward = 0;
    for &case in REVERSE {
        let real = source(case, "Real");
        // The language has no F32 form of these.
        let single = (!["softmax 0", "layerNorm 0", "attention", "exp"]
            .iter()
            .any(|name| case.0.contains(name)))
        .then(|| source(case, "F32"));
        for [m, n, p] in shapes {
            let dims = format!("m={m},n={n},p={p}");
            for pool in POOLS {
                let xs: Vec<f64> = pool
                    .iter()
                    .copied()
                    .cycle()
                    .take(2 * m * n + n * p)
                    .collect();
                let mut record = |result: Result<_, ExecutionFailure>| {
                    outcomes[usize::from(result.is_err())] += 1;
                    backward += usize::from(
                        result.is_err_and(|failure| failure.message.contains("backward")),
                    );
                };
                record(ranked(&real, &xs, &dims, |x| Constant::F64(x.to_bits())).0);
                if let Some(single) = &single {
                    let xs: Vec<_> = xs
                        .iter()
                        .map(|&x| (x as f32).clamp(-f32::MAX, f32::MAX))
                        .collect();
                    record(ranked(single, &xs, &dims, |x| Constant::F32(x.to_bits())).0);
                }
            }
        }
    }
    assert!(outcomes.iter().all(|&count| count > 300), "{outcomes:?}");
    assert!(backward > 40, "{backward}");
}

fn stores(body: &mut ssa::Body) -> impl Iterator<Item = &mut ssa::ValueId> {
    body.blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .filter_map(|instruction| match &mut instruction.op {
            Op::Store(buffer, ..) => Some(buffer),
            _ => None,
        })
}

#[test]
fn storage_verifier_rejects_corrupted_tape_reads_and_gradient_writes() {
    // Stores into a loan, unproven loads, repeated adjoints, loaned adjoints.
    let mut rejected = [0; 4];
    for &case in REVERSE {
        let source = source(case, "Real");
        let program = Program::parse(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        let entry = program.native_array(None).unwrap();
        gradient::verify_kernels(&entry.module, &entry.storage).unwrap();
        for (id, contract) in &entry.storage {
            let function = &entry.module.functions[id.0];
            let original = function.body.as_ref().unwrap();
            let params = &original.blocks[0].params;
            let find = |mode| contract.params.iter().position(|other| *other == mode);
            let loan = find(Param::Read).map(|i| params[i]);
            let adjoint = find(Param::Write).map(|i| params[i]);
            let extent = function
                .signature
                .params
                .iter()
                .position(|ty| *ty == Type::I64)
                .map(|i| params[i]);
            let mut reject = |kind: usize, body: ssa::Body| {
                let mut module = entry.module.clone();
                module.functions[id.0].body = Some(body);
                assert!(
                    gradient::verify_kernels(&module, &entry.storage).is_err(),
                    "{source}{id} accepted corruption {kind}"
                );
                rejected[kind] += 1;
            };
            if let Some(loan) = loan {
                for index in 0..stores(&mut original.clone()).count() {
                    let mut body = original.clone();
                    *stores(&mut body).nth(index).unwrap() = loan;
                    reject(0, body);
                }
            }
            if let Some(extent) = extent {
                let mut body = original.clone();
                let index = body
                    .blocks
                    .iter_mut()
                    .flat_map(|block| &mut block.instructions)
                    .find_map(|instruction| match &mut instruction.op {
                        Op::Load(_, index) => Some(index),
                        _ => None,
                    });
                if let Some(index) = index {
                    *index = extent;
                    reject(1, body);
                }
            }
            for (kind, replacement) in [(2, adjoint), (3, loan)] {
                let Some(replacement) = replacement else {
                    continue;
                };
                for block in 0..original.blocks.len() {
                    let mut body = original.clone();
                    let Some(exit) = &mut body.blocks[block].exit else {
                        continue;
                    };
                    let Terminator::TryCall { callee, args, .. } = &mut exit.term else {
                        continue;
                    };
                    let modes = &entry.storage[callee].params;
                    let target = (0..args.len()).find(|&i| {
                        modes[i] == Param::Write
                            && args[i] != replacement
                            && (kind == 3 || args.contains(&replacement))
                    });
                    if let Some(target) = target {
                        args[target] = replacement;
                        reject(kind, body);
                    }
                }
            }
        }
    }
    assert!(rejected.iter().all(|&count| count > 0), "{rejected:?}");
}

#[test]
fn reverse_kernels_retain_only_the_primals_their_rules_read() {
    let retained = |body: &str| {
        let source = source((body, 'x'), "Real");
        let program = Program::parse(&source).unwrap();
        let entry = program.native_array(None).unwrap();
        let mut result = None;
        for step in &entry.steps {
            if let StepAction::Layout(stage) = step {
                result = Some(stage.operands.len());
            }
        }
        result.unwrap()
    };
    // Sums and views move adjoints without a tape; a product needs one side.
    assert_eq!(retained("x → transpose → flatten"), 0);
    assert_eq!(retained("x + z"), 0);
    assert_eq!(retained("x × z"), 1);
    assert_eq!(retained("x @ y"), 1);
    // The root alone gives its derivative.
    assert_eq!(retained("x → sqrt"), 1);
}
