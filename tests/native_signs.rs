//! `sign` of arrays and `sumAxis 0` of a vector, with their gradients, in
//! packaged programs against the interpreter (bn-lhhu9, bn-1ygvk).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each};

/// A name, a program, its inputs, and how many of the last ones fail.
type Case = (&'static str, &'static str, &'static [&'static str], usize);

const SIGNS: &[Case] = &[
    (
        "f64",
        "main(x) : Vec F64 n → Vec F64 n ← x → sign\n",
        &["[[3,-1.5,0,-0.0,5e-324,-5e-324,1.7e308]]", "[[]]"],
        0,
    ),
    (
        "f32-matrix",
        "main(x) : Matrix F32 n k → Matrix F32 k n ← x → transpose → sign\n",
        &["[[[3,-1.5,0],[-0.0,1e-45,-3.4e38]]]", "[[[],[]]]"],
        0,
    ),
    (
        "int-matrix",
        "main(x) : Matrix Int n k → (Matrix Int n k, Int) ← (x → sign, sum(x → sign))\n",
        &["[[[3,-1],[0,-9223372036854775807]]]"],
        0,
    ),
    (
        "rows",
        "main(x) : Matrix F64 n k → Matrix F64 n k ← mapRows(r ↦ r → sign, x)\n",
        &["[[[3,-1.5],[0,2]]]"],
        0,
    ),
    (
        // Undefined at zero, as the gradient of abs is.
        "gradient",
        "main(x) : Matrix F32 v d → Matrix F32 v d ← grad(sum ((x → sign) × x), x)\n",
        &["[[[1,-2],[0.5,3]]]", "[[[1,-2],[0,3]]]", "[[[-0.0,0]]]"],
        2,
    ),
    (
        "helper",
        "f(x) : Vec F64 n → (Vec F64 n, Vec F64 n) ← (x → sign, grad(sum ((x → sign) × x × x), x))
main(x, s) : Vec F64 n × String → (Vec F64 n, Vec F64 n, String) ←
  (a, b) ← f(x)
  (a, b, s)\n",
        &["[[2,-3],\"s\"]", "[[2,0],\"s\"]"],
        1,
    ),
];

const SUMS: &[Case] = &[
    (
        "f64-sum",
        "main(x) : Vec F64 n → F64 ← x → sumAxis 0\n",
        &[
            "[[0.1,0.2,0.3]]",
            "[[-0.0]]",
            "[[]]",
            "[[1,1.7e308,1.7e308]]",
        ],
        1,
    ),
    (
        "f32-sum",
        "main(x) : Vec F32 n → (F32, Vec F32 n) ← (x → sumAxis 0, x)\n",
        &["[[0.1,0.2,0.3]]", "[[3e38,1,3e38,3e38]]"],
        1,
    ),
    (
        "int-sum",
        "main(x) : Vec Int n → Int ← x → sumAxis 0\n",
        &["[[1,2,3]]", "[[9223372036854775807,-1,1]]"],
        0,
    ),
    (
        "sum-gradient",
        "main(x) : Vec F64 n → Vec F64 n ← grad((x × x → sumAxis 0) × (x → sumAxis 0), x)\n",
        &["[[1,2,3]]", "[[]]", "[[1e200]]"],
        1,
    ),
    (
        "both-axes",
        "main(x) : Matrix F64 n k → F64 ← x → sumAxis 1 → sumAxis 0\n",
        &["[[[1,2],[3,4]]]", "[[[1,2],[1.7e308,1],[1.7e308,1]]]"],
        1,
    ),
    (
        "sum-helper",
        "f(x) : Vec F64 n → F64 ← x → sumAxis 0
main(x, s) : Vec F64 n × String → (F64, String) ← (f(x), s)\n",
        &["[[1,2],\"s\"]", "[[1,1.7e308,1.7e308],\"s\"]"],
        1,
    ),
];

fn verify(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs, failing)| {
        for fusion in [false, true] {
            let name = &format!("{name}-{fusion}");
            let mut program = packaged.program(name, source);
            program.stock = false;
            program.fusion = fusion;
            let given: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
            let runs = packaged.compare(&program, &given);
            let good = inputs.len() - failing;
            for (at, run) in runs.iter().enumerate() {
                assert_eq!(run.status.success(), at < good, "{name} {at}: {run:?}");
                if at >= good {
                    assert_eq!(diagnostic(run)["class"], "arithmetic", "{name} {at}");
                }
            }
        }
    });
}

#[test]
fn signs_and_their_gradients_match_run() {
    verify(SIGNS);
}

#[test]
fn the_only_axis_of_a_vector_can_be_summed() {
    verify(SUMS);
}
