use std::{fmt::Write, fs, process::Command};
use tessera::composite::Program;
const ATT: &str = include_str!("../examples/attention.tes");
const BLOCK: &str = include_str!("../examples/self-attention.tes");
const MAP: &str = "f : Vec Real n → Vec Real n\nf(x) ← ((x × 0.5 + -1.0) → exp → sqrt) / 2";
const STRIDE: &str = "f : Matrix Real d q × Matrix Real d k × Matrix Real v k → Matrix Real q v\nf(x,y,z) ← attention(x → transpose,y → transpose,z → transpose)";

fn values(n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| ((i * 37 + 7) % 53) as f64 / 11. - 2.)
        .collect()
}
fn numbers(s: &str) -> Vec<f64> {
    s.split(['[', ']', ',', ' ', '⟩'])
        .filter_map(|w| w.parse().ok())
        .collect()
}
fn close(s: &str, want: &[f64]) {
    let got = numbers(s);
    assert_eq!(got.len(), want.len(), "{s}");
    for (a, b) in got.iter().zip(want) {
        assert!((a - b).abs() < 1e-12, "{a} vs {b}")
    }
}
#[test]
#[ignore = "requires Lean 4.36.0"]
fn row_fusion() {
    assert!(
        Command::new("lean")
            .arg("verification/Attention.lean")
            .status()
            .unwrap()
            .success()
    );
}
#[test]
fn operations() {
    let test = |sig: &str, body: &str, x: &[f64]| {
        Program::parse(&format!("f : {sig} → {sig}\nf(x) ← {body}"))
            .unwrap()
            .run_real(x, "")
    };
    close(
        &test(
            "Matrix Real 2 2",
            "x → softmax 0",
            &[1000., -1000., 1000., -1001.],
        )
        .unwrap(),
        &[0.5, 0.7310585786300049, 0.5, 0.2689414213699951],
    );
    close(
        &test("Vec Real 2", "x → softmax 0", &[-f64::MAX, f64::MAX]).unwrap(),
        &[0., 1.],
    );
    close(
        &test("Vec Real 2", "x → layerNorm 0", &[-f64::MAX, f64::MAX]).unwrap(),
        &[-1., 1.],
    );
    close(
        &test("Vec Real 2", "x → layerNorm 0", &[0.1, 0.1]).unwrap(),
        &[0., 0.],
    );
    close(
        &Program::parse(MAP)
            .unwrap()
            .run_real(&[2., 6.], "")
            .unwrap(),
        &[0.5, 0.5 * std::f64::consts::E],
    );
    close(
        &test("Vec Real 2", "x → layerNorm 0", &[1e16, 1e16 + 2.]).unwrap(),
        &[-1. / 1.00001f64.sqrt(), 1. / 1.00001f64.sqrt()],
    );
    close(
        &test("Vec Real 2", "x + 1e-5", &[0., 1.]).unwrap(),
        &[1e-5, 1.00001],
    );
    for body in ["x → exp", "x / 0", "x → sqrt"] {
        assert!(test("Vec Real n", body, &[1000., -1.]).is_err());
    }
    assert!(test("Vec Real n", "x → softmax 0", &[]).is_err());
    for bad in [
        ATT.replace("k,v]", "q,v]"),
        ATT.replace("b,h,k,d", "b,h,k,v"),
        ATT.replace("Real", "Int"),
        MAP.replace("exp", "softmax 1"),
        MAP.replace("0.5", "1e999"),
    ] {
        assert!(Program::parse(&bad).is_err(), "{bad}");
    }
}
#[test]
fn ordered_attention() {
    let p = Program::parse(ATT).unwrap();
    for (b, h, q, k, d, v) in [
        (1, 1, 1, 1, 1, 1),
        (2, 3, 5, 7, 3, 4),
        (1, 2, 8, 3, 16, 1),
        (1, 1, 2, 3, 1, 0),
        (1, 2, 0, 3, 1, 1),
        (0, 1, 2, 3, 1, 1),
    ] {
        let dims = format!("b={b},h={h},q={q},k={k},d={d},v={v}");
        let xs = values(b * h * (q * d + k * d + k * v));
        let got = p.run_real(&xs, &dims).unwrap();
        assert_eq!(got, p.reference_real(&xs, &dims).unwrap());
        let (queries, rest) = xs.split_at(b * h * q * d);
        let (keys, vals) = rest.split_at(b * h * k * d);
        let mut want = vec![];
        for batch in 0..b * h {
            for i in 0..q {
                let weights = (0..k)
                    .map(|j| {
                        let s = (0..d)
                            .map(|l| {
                                queries[(batch * q + i) * d + l] * keys[(batch * k + j) * d + l]
                            })
                            .sum::<f64>();
                        (s / (d as f64).sqrt()).exp()
                    })
                    .collect::<Vec<_>>();
                let z = weights.iter().sum::<f64>();
                for l in 0..v {
                    want.push(
                        (0..k)
                            .map(|j| weights[j] * vals[(batch * k + j) * v + l])
                            .sum::<f64>()
                            / z,
                    );
                }
            }
        }
        close(&got, &want);
    }
    for (dims, xs) in [
        ("b=1,h=1,q=1,k=1,d=1,v=0", vec![f64::MAX, 2.]),
        ("b=1,h=1,q=1,k=0,d=1,v=1", vec![1.]),
        ("b=1,h=1,q=1,k=1,d=0,v=1", vec![1.]),
    ] {
        assert!(p.run_real(&xs, dims).is_err());
        assert!(p.reference_real(&xs, dims).is_err());
    }
}
#[test]
fn layer() {
    let p = Program::parse(BLOCK).unwrap();
    let mut xs = vec![1., 2., 3., 4.];
    // Zero query/key projections give uniform attention. Identity
    // value/output projections give [2,3] before the residual.
    xs.extend([0.; 8]);
    xs.extend([1., 0., 0., 1., 1., 0., 0., 1., 2., 3., 4., 5.]);
    let y = p.run_real(&xs, "b=1,t=2,m=2,h=2,d=1").unwrap();
    let a = 1. / 1.00001f64.sqrt();
    close(&y, &[4. - 2. * a, 5. + 3. * a, 4. - 2. * a, 5. + 3. * a]);
}
#[test]
fn standalone() {
    let dir = tempfile::tempdir().unwrap();
    let mut mods = String::new();
    for (i, (src, dims, n)) in [
        (ATT, "b=2,h=2,q=3,k=4,d=2,v=3", 104),
        (BLOCK, "b=1,t=3,m=4,h=2,d=2", 84),
        (MAP, "", 6),
        (STRIDE, "q=3,k=4,d=2,v=3", 26),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Program::parse(src).unwrap();
        let mut code = p.rust().unwrap();
        writeln!(code, "#[test] fn test(){{").unwrap();
        for x in [values(n), vec![f64::MAX; n]] {
            let expected = p.reference_real(&x, dims).ok();
            if x[0] != f64::MAX {
                assert!(expected.is_some(), "{src}")
            }
            assert_eq!(expected, p.run_real(&x, dims).ok());
            writeln!(
                code,
                "assert_eq!(kernel_dims(&{x:?},{dims:?}).ok().as_deref(),{expected:?});"
            )
            .unwrap();
        }
        code.push('}');
        fs::write(dir.path().join(format!("m{i}.rs")), code).unwrap();
        writeln!(mods, "mod m{i};").unwrap();
    }
    fs::write(dir.path().join("all.rs"), mods).unwrap();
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
