use std::{fmt::Write, fs, process::Command};
use tessera::composite::Program;

const MM: &str = include_str!("../examples/real-product.tes");
const SCORES: &str = include_str!("../examples/scores.tes");
const TRACE: &str = include_str!("../examples/trace.tes");

#[test]
#[ignore = "requires Lean 4.36.0"]
fn ordered_laws() {
    let file = "verification/Tensors.lean";
    assert!(Command::new("lean").arg(file).status().unwrap().success());
    let dir = tempfile::tempdir().unwrap();
    let mutant = dir.path().join("Bad.lean");
    let code = fs::read_to_string(file).unwrap();
    let reversed = code.replace("terms.foldl (fun x", "terms.reverse.foldl (fun x");
    assert_ne!(code, reversed);
    fs::write(&mutant, reversed).unwrap();
    let result = Command::new("lean").arg(mutant).output().unwrap();
    assert!(!result.status.success() && String::from_utf8_lossy(&result.stdout).contains("error:"));
}
const MULTI: &str = "f : Array Real [2,3,4] × Array Real [4,3,2] → Matrix Real 2 2\nf(a,b) ← einsum[ijk,kjl→li](a,b)";
const VIEW: &str = "f : Matrix Real m n → Vec Real m\nf(x) ← einsum[ji→i](x → transpose)";
const OUTER: &str = "f : Vec Real m × Vec Real n → Matrix Real m n\nf(x,y) ← einsum[i,j→ij](x,y)";
const BIAS: &str = "f : Matrix Real m n × Vec Real n → Vec Real m\nf(x,y) ← (x + y)² → sumAxis 1";

fn compare(src: &str, x: &[f64], dims: &str, expected: &str) {
    let p = Program::parse(src).unwrap();
    let want = format!("⟨result: {expected}⟩");
    assert_eq!(p.reference_real(x, dims).unwrap(), want);
    assert_eq!(p.run_real(x, dims).unwrap(), want);
}
#[test]
fn examples() {
    compare(TRACE, &[1.5, 3., 4., -0.25], "n=2", "1.25");
    compare(TRACE, &[], "n=0", "0");
    compare(VIEW, &[1., -1., 2.5, 3.], "m=2", "[0, 5.5]");
    compare(OUTER, &[1.5, -0., 2., -1.], "m=2", "[[3, -1.5], [-0, 0]]");
    compare(BIAS, &[1., 2., 3., 4., 0.5, -1.], "n=2", "[3.25, 21.25]");
    compare(MM, &[1e16, 1., -1e16, 1., 1., 1.], "m=1,n=1", "[[0]]");
    compare(SCORES, &[], "b=1,q=2,k=1,d=0", "[[[0], [0]]]");
    compare(
        "f : Vec Real n → Real\nf(x) ← sum x",
        &[0.5, 1.25],
        "",
        "1.75",
    );
    compare(
        "f : Matrix Real 2 2 → Vec Real 4\nf(x) ← x → transpose → abs → reshape [4]",
        &[-1.5, 2., -3., 4.],
        "",
        "[1.5, 3, 2, 4]",
    );
    let p = Program::parse("f : Matrix Int n n → Int\nf(x) ← einsum[ii→](x)").unwrap();
    assert_eq!(p.run_dims(&[2, 1, 0, 5], "n=2").unwrap(), "⟨result: 7⟩");
    assert!(p.run_dims(&[i64::MAX, 1, 0, 1], "n=2").is_err());
}
fn matrix(m: usize, n: usize, cell: impl Fn(usize, usize) -> f64) -> String {
    let rows = (0..m)
        .map(|i| {
            let cols = (0..n).map(|j| cell(i, j).to_string()).collect::<Vec<_>>();
            format!("[{}]", cols.join(", "))
        })
        .collect::<Vec<_>>();
    format!("[{}]", rows.join(", "))
}
#[test]
fn independent_loops() {
    let values = |count: usize| {
        (0..count)
            .map(|i| ((i * 47) % 73) as f64 / 7. - 5.)
            .collect::<Vec<_>>()
    };
    let x = values(48);
    let expected = matrix(2, 2, |l, i| {
        let mut s = 0.;
        for j in 0..3 {
            for k in 0..4 {
                s += x[i * 12 + j * 4 + k] * x[24 + k * 6 + j * 2 + l]
            }
        }
        s
    });
    compare(MULTI, &x, "", &expected);
    for m in [1, 2, 5] {
        for k in [1, 3, 17, 32] {
            for n in [1, 3, 16, 31] {
                let dims = format!("m={m},k={k},n={n}");
                let x = values((m + n) * k);
                let expected = matrix(m, n, |i, j| {
                    (0..k).fold(0., |s, h| s + x[i * k + h] * x[m * k + h * n + j])
                });
                compare(MM, &x, &dims, &expected);
                compare(
                    &MM.replace("einsum[ik,kj→ij](a,b)", "a @ b"),
                    &x,
                    &dims,
                    &expected,
                );
                let x = values(2 * (m + n) * k);
                let scores = |b: usize| {
                    matrix(m, n, |i, j| {
                        (0..k).fold(0., |s, h| {
                            s + x[(b * m + i) * k + h] * x[(2 * m + b * n + j) * k + h]
                        })
                    })
                };
                compare(
                    SCORES,
                    &x,
                    &format!("b=2,q={m},d={k},k={n}"),
                    &format!("[{}, {}]", scores(0), scores(1)),
                );
            }
        }
    }
}
#[test]
fn errors() {
    compare(
        &MM.replace("ik,kj", "ik,lj"),
        &[1., 2., 3., 4.],
        "m=1,n=1",
        "[[21]]",
    );
    for src in [
        MM.replace("ik,kj", "ik,jk"),
        MM.replace("→ij", "→ii"),
        MM.replace("→ij", "→il"),
        MM.replace("ik,", "i,"),
        MM.replacen("Real", "Int", 1),
        TRACE.replace("→ Real", "→ Int"),
        TRACE.replace("n n", "n m"),
    ] {
        assert!(Program::parse(&src).is_err(), "{src}");
    }
    let p = Program::parse(MM).unwrap();
    for x in [
        &[f64::MAX, 2.][..],
        &[f64::MAX, f64::MAX, -f64::MAX, 1., 1., 1.],
        &[f64::NAN, 0.],
        &[0., f64::INFINITY],
    ] {
        assert!(p.run_real(x, "m=1,n=1").is_err());
        assert!(p.reference_real(x, "m=1,n=1").is_err());
    }
    assert!(p.run_dims(&[1, 2], "m=1,n=1").is_err());
}
#[test]
fn native() {
    let dir = tempfile::tempdir().unwrap();
    let mut modules = String::new();
    for (i, (src, count, dims)) in [
        (MM, 96, "m=8,n=16"),
        (TRACE, 9, "n=3"),
        (SCORES, 24, "b=2,q=2,k=2"),
        (MULTI, 48, ""),
        (OUTER, 6, "m=2"),
        (BIAS, 9, "n=3"),
        (VIEW, 12, "m=3"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Program::parse(src).unwrap();
        let mut code = p.rust().unwrap();
        writeln!(code, "#[test] fn verify(){{").unwrap();
        for xs in [
            (0..count).map(|j| j as f64 / 3. - 7.).collect::<Vec<_>>(),
            vec![f64::MAX; count],
            vec![-0.; count],
        ] {
            let expected = p.reference_real(&xs, dims).ok();
            writeln!(
                code,
                "assert_eq!(kernel_dims(&{xs:?},{dims:?}).ok().as_deref(),{expected:?});"
            )
            .unwrap();
        }
        writeln!(
            code,
            "assert!(kernel_dims(&[f64::NAN;{count}],{dims:?}).is_err());}}"
        )
        .unwrap();
        fs::write(dir.path().join(format!("t{i}.rs")), code).unwrap();
        writeln!(modules, "mod t{i};").unwrap();
    }
    fs::write(dir.path().join("all.rs"), modules).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir.path())
            .args([
                "--edition=2024",
                "-O",
                "-Ctarget-cpu=native",
                "--test",
                "all.rs"
            ])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(dir.path().join("all"))
            .status()
            .unwrap()
            .success()
    );
}
