use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tessera::composite::Program;

const ENERGY: &str = include_str!("../examples/energy.tes");
const GRAD: &str = include_str!("../examples/gpu-gradient.tes");
const FIT: &str = include_str!("../examples/gpu-fit.tes");
const MLP: &str = include_str!("../examples/gpu-mlp.tes");
const LM: &str = include_str!("../examples/char-lm.tes");
const DECODER: &str = include_str!("../examples/decoder.tes");
const DECODER_DIMS: &str = "t=4,v=3,d=4,f=7";
const BATCH:&str="f : Matrix F32 n 2 × Matrix F32 n 2 × Matrix F32 n 3 → ⟨dq: Matrix F32 n 2 ∥ dk: Matrix F32 n 2 ∥ dv: Matrix F32 n 3⟩
f(q,k,v) ←
  queries ← q → reshape [2,3,2]
  keys ← k → reshape [2,3,2]
  values ← v → reshape [2,3,3]
  scores ← queries @ (keys → transpose)
  p ← causalSoftmax(scores)
  y ← (p @ values) → reshape [n,3]
  loss ← sum (y²)
  ⟨ dq: grad(loss,q)
    dk: grad(loss,k)
    dv: grad(loss,v) ⟩";

fn batch_input() -> Vec<f32> {
    (0..42)
        .map(|x| ((x * 17) % 37) as f32 / 21. - 0.8)
        .collect()
}

#[test]
fn batched_reference() {
    let model = Program::parse(BATCH).unwrap();
    let gpu = model.ptx(true).unwrap();
    assert!(gpu.contains(".entry attention_"));
    let shared = BATCH.replace("p @ values", "p @ p");
    assert!(
        !Program::parse(&shared)
            .unwrap()
            .ptx(true)
            .unwrap()
            .contains(".entry attention_")
    );
    assert_eq!(
        Program::parse(include_str!("../examples/batched.tes"))
            .unwrap()
            .ptx(true)
            .unwrap()
            .matches(".entry attention_")
            .count(),
        8
    );
    let mut data = batch_input();
    let eval = |xs: &[f32]| numbers(&model.run_f32(xs, "n=6").unwrap());
    let first = eval(&data);
    assert_eq!(first.len(), 42);
    // Changing one sequence cannot affect any other sequence's adjoints.
    data[0] += 1.;
    data[24] -= 1.;
    let second = eval(&data);
    assert_ne!(first, second);
    for range in [6..12, 18..24, 33..42] {
        assert_eq!(first[range.clone()], second[range]);
    }
    assert!(model.run_f32(&data[..35], "n=5").is_err());
}

#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn batched_device() {
    let dir = tempfile::tempdir().unwrap();
    let exe = compile(dir.path(), BATCH, "cuda-tree");
    let xs = batch_input();
    let expected = numbers(&Program::parse(BATCH).unwrap().run_f32(&xs, "n=6").unwrap());
    let text = |xs: &[f32]| xs.iter().map(f32::to_string).collect::<Vec<_>>().join(" ");
    let actual = numbers(&execute(&exe, "n=6", &text(&xs)).unwrap());
    assert_eq!(actual.len(), 42);
    for (a, b) in actual.iter().zip(expected) {
        assert!((a - b).abs() < 1e-5, "{a} vs {b}");
    }
    assert!(
        execute(&exe, "n=5", &text(&xs[..35]))
            .unwrap_err()
            .contains("reshape")
    );
}
fn decoder_inputs() -> Vec<f32> {
    let mut data = vec![0., 1., 2., 1., 1., 2., 1., 0.];
    // Embeddings, two projected heads, feed-forward and output weights.
    let count = 3 * 4 + 4 * 4 + 8 * 4 * 16 + 2 * 4 * 7 + 4 * 3;
    data.extend((0..count).map(|i| ((i * 47 + i * i * 3) % 101) as f32 / 200. - 0.25));
    data
}
const SMALL: &str = "0 1 0 1 0 1 0.3 -0.2 0.5 0.4 0.1 -0.4 0.1 -0.2 0.1 0.2 0.4 -0.1 0.2 0.3 0.2 -0.3 0.4 0.1 0.3 0.1 0.2 -0.4 0.5 0.6 -0.1 0.3";
const SMALL_DIMS: &str = "t=3,v=2,d=2";
const XOR: &str = include_str!("../examples/gpu-xor.input");
const XOR_DIMS: &str = "n=4,d=3,h=3,k=1";
const BOTH: &str =
    "f : Matrix Real m k × Matrix Real k n → ⟨db: Matrix Real k n ∥ da: Matrix Real m k⟩
f(a,b) ←
  loss ← sum ((a @ b)²)
  ⟨ db: grad(loss,b)
    da: grad(loss,a) ⟩";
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
    execute_command(&mut Command::new(bin), dims, xs)
}
fn execute_command(command: &mut Command, dims: &str, xs: &str) -> Result<String, String> {
    let mut p = command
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

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn observed_session_driver_fixture() {
    use serde_json::Value;

    let dir = tempfile::tempdir().unwrap();
    let exe = compile(dir.path(), MLP, "cuda-tree");
    assert!(
        Command::new("cc")
            .args(["-shared", "-fPIC", "-std=c11"])
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/device-observation/driver.c",)
            )
            .arg("-o")
            .arg(dir.path().join("libcuda.so.1"))
            .status()
            .unwrap()
            .success()
    );
    let run = |policy: Option<&str>, fail: bool| {
        let mut command = Command::new(&exe);
        command
            .args(["--session", "--dims", XOR_DIMS])
            .env("LD_LIBRARY_PATH", dir.path())
            .env_remove("TESSERA_GPU_GRAPH")
            .env_remove("TESSERA_GPU_TF32")
            .env_remove("FIXTURE_CAPTURE_FAIL")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(policy) = policy {
            command.args(["--observe", policy]);
        }
        if fail {
            command.env("FIXTURE_CAPTURE_FAIL", "1");
        }
        let mut child = command.spawn().unwrap();
        writeln!(
            child.stdin.take().unwrap(),
            "load {}\nstep 0 0.05\nstep 1 0.05\nstep 1 0.05\nloss\nquit",
            XOR.trim()
        )
        .unwrap();
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stderr}");
        let rows: Vec<Value> = stderr
            .lines()
            .filter_map(|line| line.strip_prefix("device-observation "))
            .map(|json| serde_json::from_str(json).unwrap())
            .collect();
        (output.stdout, rows)
    };

    let (baseline, off) = run(None, false);
    assert!(off.is_empty());
    let (application, rows) = run(Some("metadata"), false);
    assert_eq!(application, baseline);
    let nodes = rows[0]["training"]["template_launches"].as_u64().unwrap();
    assert!(nodes > 1);
    assert_eq!(rows[0]["training"]["path"], "captured");
    assert_eq!(rows[1]["accepted"]["graph_replays"], 0);
    assert_eq!(rows[1]["accepted"]["direct_launches"], 0);
    assert_eq!(rows[1]["completed"]["h2d_bytes"], 0);
    assert_eq!(rows[2]["ok"], false);
    assert!(rows[2]["device_batch_us"].is_null());
    assert_eq!(rows[3]["accepted"]["graph_replays"], 2);
    // Two optimizer launches and a final reduction for each evaluation.
    assert_eq!(rows[3]["accepted"]["direct_launches"], 4);
    assert_eq!(rows[3]["completed"], rows[3]["accepted"]);
    assert_eq!(rows[3]["accepted"]["d2h_bytes"], 4);
    assert_eq!(rows[3]["summary"]["kind"], "not_requested");
    assert!((rows[3]["device_batch_us"].as_f64().unwrap() - 20.).abs() < 0.001);
    assert_eq!(rows[4]["accepted"]["graph_replays"], 3);
    assert_eq!(rows[4]["accepted"]["d2h_bytes"], 8);

    let (application, rows) = run(Some("scalar"), true);
    assert_eq!(application, baseline);
    assert_eq!(rows[0]["training"]["path"], "capture_failed");
    assert_eq!(rows[0]["training"]["template_launches"], 0);
    assert_eq!(rows[3]["accepted"]["graph_replays"], 0);
    assert_eq!(rows[3]["accepted"]["direct_launches"], 2 * nodes + 4);
    assert_eq!(rows[3]["summary"]["copied_bytes"], 8);
    assert_eq!(rows[3]["accepted"]["d2h_bytes"], 4);
    assert_eq!(rows[2]["summary"]["kind"], "unavailable");

    let (application, rows) = run(Some("tensor"), false);
    assert_eq!(application, baseline);
    assert_eq!(rows[3]["summary"]["kind"], "tensor");
    assert_eq!(rows[3]["summary"]["scanned_bytes"], 72);
    assert_eq!(rows[3]["summary"]["copied_bytes"], 72);
    assert_eq!(rows[3]["summary"]["input"], 1);
    assert_eq!(rows[3]["accepted"]["d2h_bytes"], 4);
}

#[test]
#[ignore = "requires NVIDIA sm_80 or later"]
fn tf32_products() {
    let dir = tempfile::tempdir().unwrap();
    let src = BOTH.replace("Real", "F32");
    let exe = compile(dir.path(), &src, "cuda-tree");
    let run = |dims: &str, input: &str| {
        execute_command(Command::new(&exe).env("TESSERA_GPU_TF32", "1"), dims, input)
    };
    // Exactly representable dyadic values exercise both transpose paths,
    // including a final block with fewer than eight active warps.
    let xs = (0..(16 * 16 + 16 * 24))
        .map(|i| ((i * 37) % 19 - 9) as f32 / 16.)
        .collect::<Vec<_>>();
    let dims = "m=16,k=16,n=24";
    let text = xs.iter().map(f32::to_string).collect::<Vec<_>>().join(" ");
    let expected = Program::parse(&src).unwrap().run_f32(&xs, dims).unwrap();
    assert_eq!(numbers(&run(dims, &text).unwrap()), numbers(&expected));
    assert!(
        run("m=1,k=1,n=1", "1 1")
            .unwrap_err()
            .contains("no aligned")
    );
    assert!(
        run(dims, &"1e30 ".repeat(xs.len()))
            .unwrap_err()
            .contains("non-finite")
    );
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
    for src in [DOT, BIAS, SWAP, MAP, GRAD, FIT] {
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
    let fit = Program::parse(FIT).unwrap();
    let code = fit.ptx(true).unwrap();
    assert!(code.contains(".entry collapse(") && code.contains(".entry sgd("));
    assert_eq!(
        fit.run_real(&[1., 2., 2., 1., 0., 0., 3., 4., 6., 2.], "cols=2")
            .unwrap(),
        "⟨result: [-30, -20]⟩"
    );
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

struct Session {
    child: std::process::Child,
    lines: std::io::Lines<std::io::BufReader<std::process::ChildStdout>>,
}
impl Session {
    fn new(exe: &Path, dims: &str, load: &str) -> Self {
        use std::io::BufRead;
        let mut child = Command::new(exe)
            .args(["--session", "--dims", dims])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let mut s = Self { child, lines };
        assert_eq!(s.send(&format!("load {load}")), "ready");
        s
    }
    fn send(&mut self, cmd: &str) -> String {
        writeln!(self.child.stdin.as_mut().unwrap(), "{cmd}").unwrap();
        self.lines.next().unwrap().unwrap()
    }
    fn finish(mut self) {
        assert_eq!(self.send("quit"), "bye");
        assert!(self.child.wait().unwrap().success());
    }
}
#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn persistent() {
    let dir = tempfile::tempdir().unwrap();
    let load = "1 2 2 1 0 0 3 4 6 2";
    for target in ["cuda", "cuda-tree"] {
        let exe = compile(dir.path(), FIT, target);
        assert_eq!(
            execute(&exe, "cols=2", load).unwrap(),
            "⟨result: [-30, -20]⟩"
        );
        let mut s = Session::new(&exe, "cols=2", load);
        assert_eq!(s.send("loss"), "65");
        assert_eq!(s.send("run"), "⟨result: [-30, -20]⟩");
        for invalid in [
            "set 1 1",
            "set 0 1 2 3 NaN",
            "get 3",
            "step 0 1",
            "step 1 NaN",
            "step 10001 0.1",
            "step 1 -1",
            "step 1 0.1 extra",
        ] {
            assert!(s.send(invalid).starts_with("error:"), "{invalid}");
        }
        assert_eq!(s.send("step 1 0.05"), "ok 1");
        assert_eq!(s.send("get 1"), "[1.5, 1]");
        assert_eq!(s.send("loss"), "16.25");
        // First update is finite, second produces a finite parameter but
        // a non-finite loss. Neither update should be visible.
        assert!(s.send("step 2 1e100").contains("rolled back"));
        assert_eq!(s.send("get 1"), "[1.5, 1]");
        assert_eq!(s.send("loss"), "16.25");
        assert_eq!(s.send("set 2 1 2 2 1"), "ok");
        assert_eq!(s.send("loss"), "1.25");
        assert_eq!(s.send("step 2 0.05"), "ok 2");
        assert_eq!(s.send("get 1"), "[1.125, 1]");
        assert_eq!(s.send("get 0"), "[[1, 2], [2, 1]]");
        s.finish();
        let mut empty = Session::new(&exe, "cols=2,rows=0", "1 2");
        assert_eq!(empty.send("step 2 1"), "ok 2");
        assert_eq!(empty.send("get 1"), "[1, 2]");
        empty.finish();
    }
    let dir = tempfile::tempdir().unwrap();
    let energy = compile(dir.path(), ENERGY, "cuda-tree");
    let mut s = Session::new(&energy, "", "1 2 3");
    assert_eq!(s.send("run"), "⟨result: 14⟩");
    assert!(s.send("step 1 1").starts_with("error:"));
    assert_eq!(s.send("set 0 3 4 5"), "ok");
    assert_eq!(s.send("run"), "⟨result: 50⟩");
    s.finish();
    let grad = compile(dir.path(), GRAD, "cuda");
    let mut s = Session::new(&grad, "", "0 0 4 6");
    assert_eq!(s.send("step 1 0.125"), "ok 1");
    assert_eq!(s.send("get 0"), "[2, 3]");
    assert_eq!(s.send("loss"), "0");
    s.finish();
}

#[test]
fn dense_schedule() {
    let p = Program::parse(MLP).unwrap();
    let code = p.ptx(true).unwrap();
    for (prefix, n) in [
        ("product_", 2),
        ("left_", 1),
        ("right_", 2),
        ("map_", 2),
        ("back_", 2),
        ("seed(", 1),
    ] {
        assert_eq!(code.matches(&format!(".entry {prefix}")).count(), n);
    }
    assert!(p.gpu_rust("cublas").is_err());
    let duplicate = BOTH
        .replace("da: Matrix Real m k", "da: Matrix Real k n")
        .replace("grad(loss,a)", "grad(loss,b)");
    assert!(Program::parse(&duplicate).unwrap().ptx(false).is_err());
    assert!(Program::parse(BOTH).unwrap().ptx(false).is_ok());
}

fn numbers(text: &str) -> Vec<f32> {
    text.split([' ', ':', ',', '[', ']', '⟨', '⟩'])
        .filter_map(|s| s.parse().ok())
        .collect()
}
#[test]
fn sequence_reference() {
    let p = Program::parse(LM).unwrap();
    assert!(p.ptx(false).unwrap_err().contains("cuda-tree"));
    let ptx = p.ptx(true).unwrap();
    assert!(ptx.contains("adamw") && !ptx.contains(".f64") && !ptx.contains('$'));
    let dims = SMALL_DIMS;
    let data = numbers(SMALL);
    let expected = p.run_f32(&data, dims).unwrap();
    assert_eq!(numbers(&expected).len(), 26);
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        execute(&compile(dir.path(), LM, "cpu"), dims, SMALL).unwrap(),
        expected
    );
    let mut invalid = data.clone();
    invalid[0] = 0.25;
    assert!(p.run_f32(&invalid, dims).is_err());
    let ce =
        Program::parse("f : Matrix F32 t v × Vec F32 t → Vec F32 t\nf(x,y) ← crossEntropy(x,y)")
            .unwrap();
    assert_eq!(
        ce.run_f32(&[10000., -10000., 1.], "t=1").unwrap(),
        "⟨result: [20000]⟩"
    );
    assert!(ce.run_f32(&[1., 2., 2.], "t=1").is_err());
    let causal =
        Program::parse("f : Matrix F32 t t → Matrix F32 t t\nf(x) ← causalSoftmax(x)").unwrap();
    assert_eq!(
        causal.run_f32(&[0., 1000., 2., 2.], "t=2").unwrap(),
        "⟨result: [[1, 0], [0.5, 0.5]]⟩"
    );
    assert!(
        Program::parse(
            "f : Matrix F32 v d × Vec F32 t → Vec F32 t\nf(x,y) ← grad(sum (embedding(x,y)),y)"
        )
        .is_err()
    );
    // Check every CPU adjoint against a separate numerical derivative.
    let objective = LM.split_once("  ⟨ de:").unwrap().0;
    let loss = Program::parse(&format!(
        "{}→ F32\n{}  loss",
        objective.split_once('→').unwrap().0,
        objective.split_once('\n').unwrap().1
    ))
    .unwrap();
    let eval = |xs: &[f32]| numbers(&loss.run_f32(xs, dims).unwrap())[0];
    for (j, g) in numbers(&expected).into_iter().enumerate() {
        let mut xs = data.clone();
        xs[6 + j] += 0.005;
        let plus = eval(&xs);
        xs[6 + j] -= 0.01;
        let fd = (plus - eval(&xs)) / 0.01;
        assert!((g - fd).abs() < 0.0001, "{j}: {g} vs {fd}");
    }
}

#[test]
fn decoder_reference() {
    let model = Program::parse(DECODER).unwrap();
    let data = decoder_inputs();
    let grad = numbers(&model.run_f32(&data, DECODER_DIMS).unwrap());
    assert_eq!(grad.len(), data.len() - 8);
    assert!(model.ptx(true).unwrap().contains("VARIANCE:"));
    let objective = DECODER.split_once("  ⟨ de:").unwrap().0;
    let loss = Program::parse(&format!(
        "{}→ F32\n{}  loss",
        objective.split_once('→').unwrap().0,
        objective.split_once('\n').unwrap().1
    ))
    .unwrap();
    let eval = |xs: &[f32]| numbers(&loss.run_f32(xs, DECODER_DIMS).unwrap())[0];
    // One directional derivative per parameter tensor, covering both heads.
    let mut offset = 0;
    for count in [12, 16, 64, 64, 64, 64, 64, 64, 64, 64, 28, 28, 12] {
        let mut plus = data.clone();
        let mut minus = data.clone();
        let mut analytic = 0.;
        for i in offset..offset + count {
            let direction = ((19 * i + 7) % 31) as f32 / 31. - 0.5;
            plus[8 + i] += 0.002 * direction;
            minus[8 + i] -= 0.002 * direction;
            analytic += grad[i] * direction;
        }
        let numerical = (eval(&plus) - eval(&minus)) / 0.004;
        assert!(
            (analytic - numerical).abs() < 0.002,
            "{offset} {analytic} vs {numerical}"
        );
        offset += count;
    }
    let norm =
        Program::parse("f : Matrix F32 t d → Matrix F32 t d\nf(x) ← x → layerNorm 1").unwrap();
    assert_eq!(
        norm.run_f32(&[f32::MAX; 3], "t=1").unwrap(),
        "⟨result: [[0, 0, 0]]⟩"
    );
    assert!(norm.run_f32(&[f32::MAX, -f32::MAX], "t=1").is_err());
    assert!(norm.run_f32(&[], "t=3,d=0").is_err());
}

#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn decoder_device() {
    let dir = tempfile::tempdir().unwrap();
    let exe = compile(dir.path(), DECODER, "cuda-tree");
    let data = decoder_inputs();
    let text = data
        .iter()
        .map(f32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let expected = numbers(
        &Program::parse(DECODER)
            .unwrap()
            .run_f32(&data, DECODER_DIMS)
            .unwrap(),
    );
    let mut s = Session::new(&exe, DECODER_DIMS, &text);
    let prefix = s.send("logits 1");
    assert_eq!(numbers(&prefix).len(), 3);
    let grad = numbers(&s.send("run"));
    assert_eq!(grad.len(), expected.len());
    for (i, (x, y)) in grad.iter().zip(expected).enumerate() {
        assert!((x - y).abs() < 0.0001, "{i}: {x} vs {y}");
    }
    assert_eq!(s.send("logits 1"), prefix);
    assert_eq!(s.send("set 0 0 1 0 0"), "ok");
    assert!(s.send("append 2 2").starts_with("error:"));
    assert!(s.send("append 0 3").starts_with("error:"));
    assert_eq!(s.send("append 0 0"), s.send("logits 0"));
    assert_eq!(s.send("append 1 1"), prefix);
    let third = s.send("append 2 2");
    let fourth = s.send("append 3 1");
    assert_eq!(third, s.send("logits 2"));
    assert_eq!(fourth, s.send("logits 3"));
    assert_eq!(numbers(&s.send("run")), grad);
    assert_eq!(s.send("set 0 0 1 0 0"), "ok");
    assert_eq!(s.send("logits 1"), prefix);
    let initial = s.send("loss").parse::<f32>().unwrap();
    assert_eq!(s.send("adamw 20 0.005"), "ok 20");
    assert!(s.send("loss").parse::<f32>().unwrap() < initial);
    s.finish();
}

#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn sequence_training() {
    let sm = "f : Matrix F32 t v → Matrix F32 t v\nf(x) ← grad(sum ((x → softmax 1)²),x)";
    compare(sm, "cuda-tree", "t=2,v=3", "10000 10000 -10000 0 0 0");
    let adam = tempfile::tempdir().unwrap();
    let bin = compile(
        adam.path(),
        "f : Vec F32 n → Vec F32 n\nf(x) ← grad(sum (x²),x)",
        "cuda",
    );
    let mut opt = Session::new(&bin, "", "1 -2");
    assert_eq!(opt.send("adamw 1 0.1"), "ok 1");
    let values = numbers(&opt.send("get 0"));
    assert!((values[0] - 0.899).abs() < 2e-6 && (values[1] + 1.898).abs() < 2e-6);
    opt.finish();
    let dir = tempfile::tempdir().unwrap();
    let exe = compile(dir.path(), LM, "cuda-tree");
    let mut s = Session::new(&exe, SMALL_DIMS, SMALL);
    let expected = Program::parse(LM)
        .unwrap()
        .run_f32(&numbers(SMALL), SMALL_DIMS)
        .unwrap();
    let got = numbers(&s.send("run"));
    assert_eq!(got.len(), 26);
    for (x, y) in got.into_iter().zip(numbers(&expected)) {
        assert!((x - y).abs() < 2e-6, "{x} vs {y}")
    }
    let prefix = s.send("logits 1");
    assert_eq!(s.send("set 0 0 1 1"), "ok");
    assert_eq!(s.send("logits 1"), prefix);
    for cmd in [
        "set 0 1 -1 0",
        "set 1 0 2 1",
        "set 0 0 0.5 0",
        "logits 3",
        "adamw 1 1e100",
    ] {
        assert!(s.send(cmd).starts_with("error:"));
    }
    assert_eq!(s.send("adamw 10 0.02"), "ok 10");
    let snapshot = s.send("snapshot");
    assert!(snapshot.starts_with("tessera-adamw-v1-"));
    assert!(s.send("adamw 2 3e38").contains("rolled back"));
    assert_eq!(s.send("snapshot"), snapshot);
    let mut bad = snapshot.split_whitespace().collect::<Vec<_>>();
    bad[2] = "-1";
    assert!(
        s.send(&format!("restore {}", bad.join(" ")))
            .starts_with("error:")
    );
    assert_eq!(s.send("snapshot"), snapshot);
    assert_eq!(s.send("adamw 15 0.02"), "ok 15");
    let final_state = s.send("snapshot");
    s.finish();
    let mut resumed = Session::new(&exe, SMALL_DIMS, SMALL);
    assert_eq!(resumed.send(&format!("restore {snapshot}")), "ok");
    assert_eq!(resumed.send("adamw 15 0.02"), "ok 15");
    assert_eq!(resumed.send("snapshot"), final_state);
    resumed.finish();
    let dir = tempfile::tempdir().unwrap();
    let binary = compile(dir.path(), &MLP.replace("Real", "F32"), "cuda");
    let mut s = Session::new(&binary, XOR_DIMS, XOR.trim());
    assert_eq!(s.send("step 100 0.05"), "ok 100");
    assert!(s.send("loss").parse::<f32>().unwrap() < 0.6);
    s.finish();
}

#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn dense_training() {
    // Both derivatives must see the original inputs, even when the returned
    // fields are reversed and the two parameter buffers have different sizes.
    let reversed = tempfile::tempdir().unwrap();
    let exe = compile(reversed.path(), BOTH, "cuda");
    let mut session = Session::new(&exe, "m=1,k=1,n=2", "2 1 2");
    assert_eq!(session.send("step 1 0.125"), "ok 1");
    assert_eq!(session.send("get 0"), "[[-0.5]]");
    assert_eq!(session.send("get 1"), "[[0, 0]]");
    session.finish();
    // Record order differs from input order. All three extents differ.
    compare(
        BOTH,
        "cuda",
        "m=2,k=3,n=4",
        "1 2 3 -4 5 6 1 2 3 4 5 6 -7 8 9 10 11 12",
    );
    compare(BOTH, "cuda-tree", "m=0,k=2,n=3", "1 2 3 4 5 6");
    compare(
        MLP,
        "cuda",
        "n=2,d=2,h=3,k=1",
        "1 2 3 4 0.1 0.2 0.3 0.4 0.5 0.6 -1 2 3 1 1",
    );
    let dir = tempfile::tempdir().unwrap();
    let exe = compile(dir.path(), MLP, "cuda-tree");
    let mut s = Session::new(&exe, XOR_DIMS, XOR.trim());
    let data = XOR
        .split_whitespace()
        .map(|v| v.parse::<f64>().unwrap())
        .collect::<Vec<_>>();
    let p = Program::parse(MLP).unwrap();
    assert_eq!(s.send("run"), p.reference_real(&data, XOR_DIMS).unwrap());
    let grad = p.real_outputs(&data, XOR_DIMS).unwrap();
    for (j, (start, end)) in [(12, 21), (21, 24)].into_iter().enumerate() {
        let mut param = data[start..end].to_vec();
        let mut set = |v: &[f64]| {
            let text = v.iter().map(f64::to_string).collect::<Vec<_>>().join(" ");
            assert_eq!(s.send(&format!("set {} {text}", j + 1)), "ok");
            s.send("loss").parse::<f64>().unwrap()
        };
        for i in 0..param.len() {
            let orig = param[i];
            param[i] = orig + 1e-6;
            let hi = set(&param);
            param[i] = orig - 1e-6;
            let lo = set(&param);
            param[i] = orig;
            let fd = (hi - lo) / 2e-6;
            assert!((grad[j].values[i] - fd).abs() < 1e-8, "parameter {j}:{i}");
        }
        set(&param);
    }
    assert_eq!(s.send("step 100 0.05"), "ok 100");
    let before = [s.send("get 1"), s.send("get 2"), s.send("loss")];
    assert!(s.send("step 2 1e200").contains("rolled back"));
    assert_eq!(before, [s.send("get 1"), s.send("get 2"), s.send("loss")]);
    assert_eq!(s.send("step 400 0.05"), "ok 400");
    assert!(s.send("loss").parse::<f64>().unwrap() < 2e-9);
    s.finish();
    let abs = compile(
        dir.path(),
        "f : Vec Real n → Vec Real n\nf(x) ← grad(sum (x → abs),x)",
        "cuda",
    );
    let mut s = Session::new(&abs, "", "-1 2");
    assert_eq!(s.send("run"), "⟨result: [-1, 1]⟩");
    assert!(s.send("step 1 1").contains("undefined at zero"));
    assert_eq!(s.send("get 0"), "[-1, 2]");
    s.finish();
}
