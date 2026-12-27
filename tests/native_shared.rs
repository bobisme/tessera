//! Steps with equal kernels share one function in packaged native programs
//! (bn-11hs5). Each failure still names its own step, as the interpreter does.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each};
use std::collections::BTreeSet;

const MAX: i64 = i64::MAX;

/// Compare every input, and require that a failure was seen at each of these
/// lines and no other.
fn verify(name: &str, source: &str, fusion: bool, cases: &[(&str, String)], lines: &[u64]) {
    let packaged = Packaged::new();
    let mut program = packaged.program(name, source);
    program.fusion = fusion;
    let cases: Vec<_> = cases
        .iter()
        .map(|(dims, input)| (*dims, input.as_str()))
        .collect();
    let runs = packaged.compare(&program, &cases);
    assert!(runs.iter().any(|run| run.status.success()), "{name}");
    let seen: BTreeSet<_> = runs
        .iter()
        .filter(|run| !run.status.success())
        .map(|run| diagnostic(run)["declaration"]["line"].as_u64().unwrap())
        .collect();
    assert_eq!(seen, lines.iter().copied().collect(), "{name}");
}

/// Four sums and two products of one shape. With fusion they are one region,
/// whose replay finds the first failing step before the first lane.
fn arithmetic(fusion: bool) {
    let source = "\
f(x,y) : Matrix I64 m n × Matrix I64 m n → Matrix I64 m n ←
  a ← x + y
  b ← a + y
  c ← b × y
  d ← c + y
  e ← d × y
  e + y
";
    let case = |cells: &[i64]| {
        let text: Vec<_> = cells.iter().map(i64::to_string).collect();
        ("m=1,n=2", text.join(" "))
    };
    let half = MAX / 2;
    let cases = [
        case(&[1, 2, 3, 4]),
        // Each step fails in turn: two cells of x, then two of y.
        case(&[0, MAX, 1, 1]),
        case(&[1, MAX - 1, 1, 1]),
        case(&[1, half, 1, 2]),
        case(&[1, MAX - 2, 1, 1]),
        case(&[1, MAX / 4, 1, 2]),
        case(&[1, MAX - 3, 1, 1]),
        // A later step would fail at an earlier lane.
        case(&[MAX - 3, MAX, 1, 1]),
        case(&[half, MAX - 1, 2, 1]),
        case(&[MAX / 4, MAX - 2, 2, 1]),
        // Other shapes run the ordered steps.
        ("m=0,n=2", String::new()),
    ];
    verify("arithmetic", source, fusion, &cases, &[2, 3, 4, 5, 6, 7]);
}

#[test]
fn a_shared_sum_names_its_step() {
    arithmetic(false);
}

#[test]
fn a_fused_region_with_equal_steps_names_the_right_one() {
    arithmetic(true);
}

/// A sum ends the region, and another sum uses the same kernel outside it.
#[test]
fn a_fused_reduction_names_its_step() {
    let source = "\
f(x) : Matrix I64 m n → I64 ←
  a ← (x + x) + x
  s ← sum a
  t ← sum (x × x)
  s + t
";
    let third = MAX / 3;
    let cases = [
        ("m=1,n=2", "1 2".to_owned()),
        ("m=1,n=2", format!("1 {MAX}")),
        ("m=1,n=2", format!("1 {}", third + 1)),
        ("m=1,n=2", format!("{third} {third}")),
        ("m=1,n=2", "3037000499 3037000499".to_owned()),
        ("m=1,n=1", "3037000499".to_owned()),
    ];
    for fusion in [false, true] {
        verify("reduction", source, fusion, &cases, &[2, 3, 4, 5]);
    }
}

/// Kernels whose buffers and extents are metadata.
#[test]
fn shared_layout_kernels_name_their_step() {
    const PROGRAMS: &[(&str, &str, &[(&str, &str)], &[u64])] = &[
        (
            "windows",
            "f(x) : Vec I64 n → I64 ←\n  a ← x → windowSum 2\n  b ← a → windowSum 2\n  c ← b → windowSum 2\n  sum c\n",
            &[
                ("", "1 2 3 4 5"),
                ("", "1 2 9223372036854775807 1 1"),
                (
                    "",
                    "576460752303423488 576460752303423488 576460752303423488 576460752303423488 576460752303423488",
                ),
                ("", "4611686018427387903 4611686018427387903 1 1 1"),
                (
                    "",
                    "2305843009213693951 2305843009213693951 2305843009213693951 2305843009213693951 0",
                ),
            ],
            &[2, 3, 4, 5],
        ),
        (
            "products",
            "f(x,y) : Matrix I64 n n × Matrix I64 n n → Matrix I64 n n ←\n  a ← x @ y\n  b ← a @ y\n  b @ y\n",
            &[
                ("n=1", "3 2"),
                ("n=1", "9223372036854775807 2"),
                ("n=1", "4611686018427387903 2"),
                ("n=1", "2305843009213693951 2"),
                ("n=2", "1 2 3 4 1 0 0 1"),
                ("n=2", "9223372036854775807 1 0 0 1 0 1 0"),
            ],
            &[2, 3, 4],
        ),
        (
            "contractions",
            "f(x,y) : Matrix F64 n n × Matrix F64 n n → Matrix F64 n n ←\n  a ← einsum[ij,ij→ij](x,y)\n  b ← einsum[ij,ij→ij](a,y)\n  einsum[ij,ij→ij](b,y)\n",
            &[
                ("n=1", "3 2"),
                ("n=1", "1e300 1e100"),
                ("n=1", "1e200 1e100"),
                ("n=1", "1e100 1e100"),
            ],
            &[2, 3, 4],
        ),
        (
            "normalized",
            "f(x,s) : Matrix F32 m k × Matrix F32 m k → Matrix F32 m k ←\n  a ← x → layerNorm 1\n  b ← s → layerNorm 1\n  a + b\n",
            &[
                ("m=2,k=2", "1 2 3 4 0 1 1 0"),
                ("m=2,k=2", "1 1e30 3 4 0 1 1 0"),
                ("m=2,k=2", "1 2 3 4 0 1 1 1e30"),
                ("m=2,k=2", "1 1e30 3 4 0 1 1 1e30"),
            ],
            &[2, 3],
        ),
        (
            "items",
            "f(x) : Matrix I64 m n → Matrix I64 m n ←\n  a ← x + x\n  b ← mapRows(r ↦ (r + r) + r, a)\n  b + b\n",
            &[
                ("m=2,n=2", "1 2 3 4"),
                ("m=2,n=2", "1 2 3 9223372036854775807"),
                ("m=2,n=2", "1 2 3 4611686018427387903"),
                ("m=2,n=2", "1 2 3 2305843009213693951"),
                ("m=2,n=2", "1 2 3 1537228672809129300"),
            ],
            &[2, 3, 4],
        ),
    ];
    each(PROGRAMS, |(name, source, cases, lines)| {
        let cases: Vec<_> = cases
            .iter()
            .map(|&(dims, input)| (dims, input.to_owned()))
            .collect();
        verify(name, source, false, &cases, lines);
    });
}
