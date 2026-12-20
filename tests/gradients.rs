use std::{fmt::Write, fs, process::Command};
use tessera::composite::Program;

const FIT: &str = include_str!("../examples/gradient.tes");
const STEP: &str = include_str!("../examples/attention-step.tes");
const DIMS: &str = "b=1,t=3,m=4,h=2,d=2";
fn data(n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| ((i * 37 + 9) % 83) as f64 / 64. - 0.55)
        .collect()
}
fn numbers(s: &str) -> Vec<f64> {
    s.split(['[', ']', ',', ' ', '⟩'])
        .filter_map(|w| w.parse().ok())
        .collect()
}
fn run(p: &Program, x: &[f64], dims: &str) -> Vec<f64> {
    let result = p.run_real(x, dims).unwrap();
    assert_eq!(result, p.reference_real(x, dims).unwrap());
    numbers(&result)
}
fn check(x: &[f64], gradient: &[f64], offset: usize, loss: impl Fn(&[f64]) -> f64) {
    let mut values = x.to_vec();
    for (i, &actual) in gradient.iter().enumerate() {
        let j = i + offset;
        let h = 1e-5;
        values[j] = x[j] + h;
        let plus = loss(&values);
        values[j] = x[j] - h;
        let minus = loss(&values);
        values[j] = x[j];
        let expected = (plus - minus) / (2. * h);
        assert!(
            (actual - expected).abs() < 2e-6 * (1. + expected.abs()),
            "input {j}: {actual} vs {expected}"
        );
    }
}
#[test]
#[ignore = "requires Lean 4.36.0"]
fn pairing_laws() {
    let src = "verification/Gradients.lean";
    assert!(Command::new("lean").arg(src).status().unwrap().success());
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("Bad.lean");
    let code = fs::read_to_string(src).unwrap();
    let mutant = code.replace("(seed * x + seed * x)", "(seed * x)");
    assert_ne!(code, mutant);
    fs::write(&bad, mutant).unwrap();
    let result = Command::new("lean").arg(bad).output().unwrap();
    assert!(!result.status.success() && String::from_utf8_lossy(&result.stdout).contains("error:"));
}
#[test]
fn attention_step() {
    let p = Program::parse(STEP).unwrap();
    let mut x = data(96);
    let y = run(&p, &x, DIMS);
    let fields = p.real_outputs(&x, DIMS).unwrap();
    assert_eq!(fields[0].name, "loss");
    assert!(fields[0].shape.is_empty());
    assert_eq!(fields[1].shape, [4, 2, 2]);
    assert_eq!(
        fields
            .iter()
            .flat_map(|f| f.values.iter().copied())
            .collect::<Vec<_>>(),
        y
    );
    let trace = p.inspect_real(&x, DIMS).unwrap();
    assert_eq!(trace.matches("d%19/d%19").count(), 1);
    assert!(trace.contains("d%19/d%11"));
    assert_eq!(y.len(), 73);
    let grad = y[1..]
        .iter()
        .zip(&x[12..84])
        .map(|(new, old)| (old - new) / 0.001)
        .collect::<Vec<_>>();
    let forward = include_str!("../examples/self-attention.tes");
    let predict = Program::parse(forward).unwrap();
    let objective = |xs: &[f64]| {
        numbers(&predict.reference_real(&xs[..84], DIMS).unwrap())
            .iter()
            .zip(&xs[84..])
            .map(|(pred, t)| (pred - t) * (pred - t))
            .sum::<f64>()
    };
    assert_eq!(y[0], objective(&x));
    check(&x, &grad, 12, objective);
    x[12..84].copy_from_slice(&y[1..]);
    assert!(objective(&x) < y[0]);
    assert_eq!(p.rust().unwrap().matches("=reverse(&[").count(), 1);
}
#[test]
fn finite_differences() {
    let x = data(12);
    for body in [
        "((x → transpose → reshape [2,6])² → sumAxis 0)²",
        "(x → softmax 0)²",
        "(x → layerNorm 1) × x",
        "((x + 2) → sqrt → exp) / (x + 1)",
        "(x → abs) + (x → sign)",
        "(x @ (x → transpose))²",
        "einsum[ii→i](x @ (x → transpose))",
        "einsum[ij,ik→kj](x,x)²",
        "(x + (x → sumAxis 0))²",
        "attention(x,x,x)²",
        "attention(x → transpose,x → transpose,x → transpose)²",
        "einsum[ij→ji](x)²",
        "einsum[ij→](x)",
        "(x → flatten)²",
    ] {
        let src = format!("f : Matrix Real 3 4 → Matrix Real 3 4\nf(x) ← grad(sum ({body}),x)");
        let p = Program::parse(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
        let gradient = run(&p, &x, "");
        assert_eq!(gradient.len(), 12);
        let loss =
            Program::parse(&format!("f : Matrix Real 3 4 → Real\nf(x) ← sum ({body})")).unwrap();
        check(&x, &gradient, 0, |x| {
            numbers(&loss.reference_real(x, "").unwrap())[0]
        });
    }
}

#[test]
fn sliced_and_compacted_primals_scatter_gradients_in_logical_order() {
    let train = Program::parse(
        "f : Matrix Real 2 3 → Matrix Real 2 3
f(x) ←
  window ← x → transpose → sliceAxis 0 1 3 → compact
  loss ← sum (window²)
  grad(loss, x)",
    )
    .unwrap();
    let x = [1., 2., 3., 4., 5., 6.];
    assert_eq!(run(&train, &x, ""), [0., 4., 6., 0., 10., 12.]);
    let trace = train.inspect_real(&x, "").unwrap();
    assert!(trace.contains("Slice(0, 1)"), "{trace}");
}
#[test]
fn fanout_and_failures() {
    let p = Program::parse(FIT).unwrap();
    let y = run(&p, &[1., 2., 3., 4., 0., 0., 1., 2.], "n=2,d=2");
    assert_eq!(y, [5., -14., -20., 0.7000000000000001, 1.]);
    let p =
        Program::parse("f : Vec Real n × Vec Real n → Vec Real n\nf(x,y) ← grad(sum (x → sqrt),y)")
            .unwrap();
    assert_eq!(run(&p, &[0., 0., 1., 2.], ""), [0., 0.]);
    let p = Program::parse("f : Vec Real n → Vec Real n\nf(x) ← grad(sum (x² + x²),x)").unwrap();
    assert_eq!(run(&p, &[1., -3.], ""), [4., -12.]);
    assert!(run(&p, &[], "").is_empty());
    for expr in ["grad(x,x)", "grad(sum x,x²)", "grad(sum (grad(sum x,x)),x)"] {
        assert!(Program::parse(&format!("f : Vec Real n → Vec Real n\nf(x) ← {expr}")).is_err());
    }
    for body in ["x → abs", "x → sqrt", "x → sign", "x × 1e308 × 1e308"] {
        let p = Program::parse(&format!(
            "f : Vec Real n → Vec Real n\nf(x) ← grad(sum ({body}),x)"
        ))
        .unwrap();
        assert!(p.run_real(&[0.], "").unwrap_err().contains("backward"));
    }
}
#[test]
fn native() {
    let dir = tempfile::tempdir().unwrap();
    let mut mods = String::new();
    for (i,(src,dims,n)) in [
        (FIT,"n=2,d=2",8),(STEP,DIMS,96),
        ("f : Matrix Real 3 4 → Matrix Real 3 4\nf(x) ← grad(sum ((x @ (x → transpose) → softmax 1)²),x)","",12),
        ("f : Vec Real n → Vec Real n\nf(x) ← grad(sum (x → abs),x)","",3)
    ].into_iter().enumerate(){
        let p=Program::parse(src).unwrap();
        let mut code=p.rust().unwrap();
        writeln!(code,"#[test] fn test(){{").unwrap();
        for x in [data(n),vec![0.;n],vec![f64::MAX;n]]{
            let expected=p.reference_real(&x,dims).ok();
            writeln!(code,"assert_eq!(kernel_dims(&{x:?},{dims:?}).ok().as_deref(),{expected:?});").unwrap();
        }
        code.push('}');
        fs::write(dir.path().join(format!("m{i}.rs")),code).unwrap();
        writeln!(mods,"mod m{i};").unwrap();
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
