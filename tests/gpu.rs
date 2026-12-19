use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tessera::composite::Program;

const ENERGY: &str = include_str!("../examples/energy.tes");
const GRAD: &str = include_str!("../examples/gpu-gradient.tes");
const DOT: &str = "f : Matrix F32 m k × Matrix F32 k n → Matrix F32 m n\nf(x,y) ← x @ y";
const BIAS: &str = "f : Matrix F32 m n × Vec F32 n → Matrix F32 m n\nf(x,y) ← (x + y) × 2.5";
const SWAP: &str = "f : Matrix Real m n → Matrix Real n m\nf(x) ← x → transpose";
const SUM: &str = "f : Vec F32 n → F32\nf(x) ← sum x";
const MAP: &str = "f : Vec F32 n → Vec F32 n\nf(x) ← ((x → abs) → sqrt) / 2";
fn compile(dir: &Path, src: &str, target: &str) -> std::path::PathBuf {
    let file = dir.join("program.tes");
    fs::write(&file, src).unwrap();
    let dest = dir.join(target);
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(&file)
        .args(["--target", target, "-o"])
        .arg(&dest)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    dest
}
fn execute(bin: &Path, dims: &str, xs: &str) -> Result<String, String> {
    let mut p = Command::new(bin)
        .args(["--dims", dims])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(xs.as_bytes()).unwrap();
    let result = p.wait_with_output().unwrap();
    if !result.status.success() {
        return Err(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    Ok(String::from_utf8(result.stdout).unwrap().trim().to_owned())
}
#[test]
#[ignore = "requires Lean 4.36.0"]
fn reduction_laws() {
    assert!(
        Command::new("lean")
            .arg("verification/Gpu.lean")
            .status()
            .unwrap()
            .success()
    );
}
#[test]
fn precision_and_export_without_driver() {
    let p = Program::parse(SUM).unwrap();
    assert_eq!(
        p.run_f32(&[16777216., 1., -16777216.], "").unwrap(),
        "⟨result: 0⟩"
    );
    let f64p = Program::parse(&SUM.replace("F32", "F64")).unwrap();
    assert_eq!(
        f64p.run_real(&[16777216., 1., -16777216.], "").unwrap(),
        "⟨result: 1⟩"
    );
    assert!(p.run_real(&[], "").is_err());
    let energy = Program::parse(ENERGY).unwrap();
    assert!(energy.run_f32(&[f32::MAX], "").is_err());
    assert!(energy.run_f32(&[f32::NAN], "").is_err());
    assert!(energy.ptx(true).unwrap().contains("bar.sync"));
    assert!(!energy.ptx(false).unwrap().contains("bar.sync"));
    for src in [DOT, BIAS, SWAP, MAP, GRAD] {
        assert!(Program::parse(src).unwrap().ptx(false).is_ok())
    }
    assert!(
        Program::parse(include_str!("../examples/attention.tes"))
            .unwrap()
            .ptx(false)
            .is_err()
    );
    assert!(Program::parse(&SUM.replacen("F32", "F64", 1)).is_err());
    assert!(Program::parse(&SUM.replace("sum x", "sum (x × 1e80)")).is_err());
    assert!(energy.gpu_rust("cublas").is_err());
}
#[test]
#[cfg(target_os = "linux")]
fn independent_builds() {
    let dir = tempfile::tempdir().unwrap();
    let cpu = compile(dir.path(), ENERGY, "cpu");
    assert_eq!(execute(&cpu, "", "1 2 3").unwrap(), "⟨result: 14⟩");
    let gpu = compile(dir.path(), ENERGY, "cuda-tree");
    // An invalid library shadows any installed driver. No toolkit is used.
    fs::write(dir.path().join("libcuda.so.1"), b"missing driver").unwrap();
    let output = Command::new(gpu)
        .env("LD_LIBRARY_PATH", dir.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot load libcuda.so.1"));
}

fn compare(src: &str, target: &str, dims: &str, text: &str) {
    let p = Program::parse(src).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let bin = compile(dir.path(), src, target);
    let want = if p.f32_inputs() {
        p.run_f32(
            &text
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect::<Vec<_>>(),
            dims,
        )
    } else {
        p.reference_real(
            &text
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect::<Vec<_>>(),
            dims,
        )
    }
    .unwrap();
    assert_eq!(execute(&bin, dims, text).unwrap(), want);
}
#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn device() {
    let sums = tempfile::tempdir().unwrap();
    let tree = compile(sums.path(), SUM, "cuda-tree");
    let ordered = compile(sums.path(), SUM, "cuda");
    let cancellation = "1e20 -1e20 1";
    assert_eq!(execute(&ordered, "", cancellation).unwrap(), "⟨result: 1⟩");
    assert_eq!(execute(&tree, "", cancellation).unwrap(), "⟨result: 0⟩");
    for (src, dims, text) in [
        (GRAD, "", "1 -2 0.5 4 5 6"),
        (SWAP, "m=2", "1 2 3 4 5 6"),
        (DOT, "m=2,n=2", "1 2 3 4 5 6 7 8 9 10 11 12"),
        (BIAS, "n=3", "1 2 3 4 5 6 7 8 9"),
        (MAP, "", "0 -1 0.01 4 16 1e-40"),
        (SUM, "", "16777216 1 -16777216"),
        (ENERGY, "", "0.1 -0.4 6 7.1"),
    ] {
        compare(src, "cuda", dims, text)
    }
    let dir = tempfile::tempdir().unwrap();
    let energy = compile(dir.path(), ENERGY, "cuda-tree");
    for n in [0, 1, 255, 256, 257, 65536, 65537, 1000003] {
        let got = execute(&energy, "", &"1 ".repeat(n)).unwrap();
        assert_eq!(got, format!("⟨result: {n}⟩"));
    }
    for input in ["NaN", "inf", "3e38", "1.5e19 1.5e19"] {
        assert!(execute(&energy, "", input).is_err())
    }
    let masked = compile(
        dir.path(),
        "f : Vec F32 n → Vec F32 n\nf(x) ← x / (x × x)",
        "cuda",
    );
    assert!(
        execute(&masked, "", "1e30")
            .unwrap_err()
            .contains("non-finite GPU intermediate")
    );
}
#[test]
#[ignore = "requires NVIDIA driver and optional cuBLAS"]
fn blas() {
    for src in [DOT, include_str!("../examples/real-product.tes")] {
        compare(src, "cublas", "m=2,n=3", "1 2 3 4 5 6 7 8 9 10");
    }
}
