//! Array kernels against the interpreter, and corrupted ones against the
//! storage verifier.
use super::*;
use ssa::storage::Param;
use ssa::{Op, Type};

/// Results over `x : m n`, `y : n p` and `z : m n`, with their shapes.
const FORWARD: &[(&str, &str)] = &[
    ("(x @ y)²", "m p"),
    ("(x @ (x → transpose))²", "m m"),
    ("((x @ y) → exp) + 1", "m p"),
    ("(x → sqrt) × z", "m n"),
    ("((x → transpose)² + 1 → sqrt) / (z → transpose)", "n m"),
    ("(x² → sqrt → sqrt) + (x² → sqrt) × 1e30", "m n"),
    ("x / z - z", "m n"),
    ("x / z / x", "m n"),
    ("(x - (z → sumAxis 0)) × x", "m n"),
    ("(sum x) × z / (sum z)", "m n"),
    ("(x → softmax 1) × z", "m n"),
    ("(x → softmax 0)²", "m n"),
    ("(x → layerNorm 1) × x", "m n"),
    ("(x → layerNorm 1) × z + x × z", "m n"),
    ("(x → layerNorm 0) × z", "m n"),
    ("einsum[ij,jk→ik](x,y)²", "m p"),
    ("einsum[ij,ik→kj](x,x) × einsum[ij,ik→jk](x,z)", "n n"),
    ("einsum[ij→ji](x)²", "n m"),
    ("einsum[ij→](x) × x", "m n"),
    ("attention(x,z,z)²", "m n"),
    ("attention(x,x,x)²", "m n"),
];

fn source((body, result): (&str, &str), real: &str) -> String {
    format!(
        "f : Matrix {real} m n × Matrix {real} n p × Matrix {real} m n → Matrix {real} {result}\n\
         f(x,y,z) ← {body}\n"
    )
}

#[test]
fn array_kernels_match_the_oracle_on_values_and_failures() {
    const POOLS: &[&[f64]] = &[
        &[1., -2., 3., 0.5, -0.25, 7., 1.5, -3., 0.125],
        &[-0.0, 0.0, 1., -1., 2.],
        &[1e200, -1e200, 1e-300, 3., 1e154],
        &[1e19, -1e19, 1., 1e-38, 3e-45],
        &[f64::MAX, 1., -f64::MAX],
        &[f64::from_bits(1), 2., -f64::from_bits(1)],
        &[5.],
        &[1e-170, -1e-165, 1e-160],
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
    for &case in FORWARD {
        let real = source(case, "F64");
        // The language has no F32 form of these.
        let single = (!["softmax 0", "layerNorm 0", "attention", "exp"]
            .iter()
            .any(|name| case.0.contains(name)))
        .then(|| source(case, "F32"));
        for [m, n, p] in shapes {
            let dims = format!("m={m},n={n},p={p}");
            for pool in POOLS {
                let count = 2 * m * n + n * p;
                let xs: Vec<f64> = pool.iter().copied().cycle().take(count).collect();
                let result = ranked(&real, &xs, &dims, |x| Constant::F64(x.to_bits())).0;
                outcomes[usize::from(result.is_err())] += 1;
                if let Some(single) = &single {
                    let xs: Vec<_> = xs
                        .iter()
                        .map(|&x| (x as f32).clamp(-f32::MAX, f32::MAX))
                        .collect();
                    let result = ranked(single, &xs, &dims, |x| Constant::F32(x.to_bits())).0;
                    outcomes[usize::from(result.is_err())] += 1;
                }
            }
        }
    }
    assert!(outcomes.iter().all(|&count| count > 300), "{outcomes:?}");
}

/// Square matrices of scores, which exist only for F32. No finite scores fail.
#[test]
fn causal_softmax_matches_the_oracle_at_its_limits() {
    const POOLS: &[&[f32]] = &[
        &[1., -2., 3., 0.5, -0.25, 7., 1.5],
        &[-0.0, 0.0, 1.],
        &[5.],
        // Weights that vanish, and differences that overflow.
        &[0., -87., -103.5, -104., -200.],
        &[f32::MAX, 1., f32::MIN, 0.],
        &[1e38, -3e38, 2e38, 1e-45],
    ];
    for body in ["causalSoftmax(x)", "causalSoftmax(x) × z"] {
        for shape in ["Matrix F32 n n", "Array F32 [b,n,n]"] {
            let source = format!("f : {shape} × {shape} → {shape}\nf(x,z) ← {body}\n");
            for [b, n] in [[1, 3], [1, 1], [2, 4], [1, 0], [0, 2]] {
                let (dims, count) = match shape.contains('b') {
                    true => (format!("b={b},n={n}"), b * n * n),
                    false => (format!("n={n}"), n * n),
                };
                for pool in POOLS {
                    for factor in POOLS {
                        let cells = pool.iter().copied().cycle().take(count);
                        let factors = factor.iter().copied().cycle().take(count);
                        let cells: Vec<_> = cells.chain(factors).collect();
                        let encode = |x: f32| Constant::F32(x.to_bits());
                        let result = ranked(&source, &cells, &dims, encode).0;
                        assert!(result.is_ok(), "{source} {dims}: {result:?}");
                    }
                }
            }
        }
    }
}

fn instructions(body: &mut ssa::Body) -> impl Iterator<Item = &mut Op> {
    body.blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .map(|instruction| &mut instruction.op)
}

#[test]
fn storage_verifier_rejects_corrupted_array_kernels() {
    // Stores into a loan, and unproven loads.
    let mut rejected = [0; 2];
    for &case in FORWARD {
        let source = source(case, "F64");
        let program = Program::parse(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        let entry = program.native_array(None).unwrap();
        layouts::verify_kernels(&entry.module, &entry.storage).unwrap();
        for (id, contract) in &entry.storage {
            let function = &entry.module.functions[id.0];
            let original = function.body.as_ref().unwrap();
            let params = &original.blocks[0].params;
            let types = &function.signature.params;
            let mut reject = |kind: usize, body: ssa::Body| {
                let mut module = entry.module.clone();
                module.functions[id.0].body = Some(body);
                assert!(
                    layouts::verify_kernels(&module, &entry.storage).is_err(),
                    "{source}{id} accepted corruption {kind}"
                );
                rejected[kind] += 1;
            };
            let loan = contract.params.iter().position(|mode| *mode == Param::Read);
            if let Some(loan) = loan {
                let stores = |op: &Op| matches!(op, Op::Store(..));
                let count = instructions(&mut original.clone())
                    .filter(|op| stores(op))
                    .count();
                for index in 0..count {
                    let mut body = original.clone();
                    let mut found = instructions(&mut body).filter(|op| stores(op));
                    let Some(Op::Store(buffer, ..)) = found.nth(index) else {
                        unreachable!()
                    };
                    *buffer = params[loan];
                    drop(found);
                    reject(0, body);
                }
            }
            // The extent of an axis is one past its last index.
            if let Some(extent) = types.iter().position(|ty| *ty == Type::I64) {
                let mut body = original.clone();
                let index = instructions(&mut body).find_map(|op| match op {
                    Op::Load(_, index) => Some(index),
                    _ => None,
                });
                if let Some(index) = index {
                    *index = params[extent];
                    reject(1, body);
                }
            }
        }
    }
    assert!(rejected.iter().all(|&count| count > 0), "{rejected:?}");
}
