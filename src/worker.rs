use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::{env, fs, path::PathBuf};
use tessera::verification::{
    Backend, Batch, Claim, Evidence,
    lean::{example, theorem},
};

fn lean() -> PathBuf {
    if let Some(path) = env::var_os("TESSERA_LEAN") {
        return path.into();
    }
    if let Ok(out) = Command::new("mise").args(["where", "lean@4.36.0"]).output()
        && out.status.success()
    {
        return PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("bin/lean");
    }
    "lean".into()
}

pub struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Worker {
    pub fn start() -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("StableTop.lean"),
            include_str!("../verification/StableTop.lean"),
        )?;
        fs::write(
            dir.path().join("Worker.lean"),
            include_str!("../verification/Worker.lean"),
        )?;
        let bin = lean();
        // Worker.lean calls findSysroot; a plain `lean` on PATH may be a
        // different version or an unconfigured toolchain shim.
        let prefix = Command::new(&bin).arg("--print-prefix").output()?;
        if !prefix.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&prefix.stderr).into_owned(),
            ));
        }
        let root = String::from_utf8_lossy(&prefix.stdout);
        let command = || {
            let mut cmd = Command::new(&bin);
            cmd.current_dir(dir.path())
                .env("LEAN_PATH", dir.path())
                .env("LEAN_SYSROOT", root.trim());
            cmd
        };
        let build = command()
            .args([
                "-DwarningAsError=true",
                "-o",
                "StableTop.olean",
                "StableTop.lean",
            ])
            .output()?;
        if !build.status.success() {
            return Err(io::Error::other(format!(
                "building StableTop: {}{}",
                String::from_utf8_lossy(&build.stdout),
                String::from_utf8_lossy(&build.stderr)
            )));
        }
        let mut child = command()
            .args(["--run", "Worker.lean"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut worker = Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            _dir: dir,
        };
        let mut ready = String::new();
        worker.output.read_line(&mut ready)?;
        if ready.trim() != "ready" {
            return Err(io::Error::other(format!(
                "worker failed to initialize: {ready}"
            )));
        }
        Ok(worker)
    }

    fn submit(&mut self, claims: &[Claim]) -> io::Result<Batch> {
        // Only the compiler generates commands; never send the .tes source.
        if claims.is_empty() {
            return Err(io::Error::other("missing Lean obligations"));
        }
        let mut body = String::from("open StableTop\n");
        let mut composed = 0;
        let mut keys = Vec::new();
        for &claim in claims {
            if matches!(claim, Claim::Composed(_)) {
                let name = format!("tesseraProof{composed}");
                composed += 1;
                body.push_str(&example(claim).replacen("example ", &format!("theorem {name} "), 1));
                keys.push(name);
            } else {
                body.push_str(&example(claim));
                keys.push(theorem(claim).to_owned());
            }
            body.push('\n');
        }
        serde_json::to_writer(&mut self.input, &body)?;
        self.input.write_all(b"\n")?;
        self.input.flush()?;
        let mut line = String::new();
        if self.output.read_line(&mut line)? == 0 {
            return Err(io::Error::other("worker stopped without a verdict"));
        }
        let reply: serde_json::Value = serde_json::from_str(&line)?;
        if reply["ok"] != true || !reply["diagnostics"].is_array() {
            return Err(io::Error::other(format!(
                "Lean did not confirm the proof: {reply}"
            )));
        }
        let version = reply["version"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing checker version"))?;
        let mut batch = Batch::new();
        for (&claim, key) in claims.iter().zip(keys) {
            let rule = theorem(claim);
            let axioms: Vec<String> = serde_json::from_value(reply["rules"][&key].clone())?;
            for dep in &axioms {
                if !matches!(dep.as_str(), "propext" | "Quot.sound" | "Classical.choice") {
                    return Err(io::Error::other(format!("unexpected {rule} axiom: {dep}")));
                }
            }
            batch.insert(
                claim,
                Evidence {
                    checker: format!("Lean {version}"),
                    rule,
                    axioms,
                },
            );
        }
        Ok(batch)
    }
}

#[derive(Default)]
pub struct LeanBackend(Option<Worker>);

#[test]
#[ignore = "requires Lean 4.36.0"]
fn integer_contract_specification() {
    let output = Command::new(lean())
        .args(["-DwarningAsError=true", "verification/SortLaws.lean"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{text} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("'IntegerContract.specifies_sort' depends on axioms:"));
    assert!(!text.contains("sorryAx"));
}

impl Backend for LeanBackend {
    fn check(&mut self, claims: &[Claim]) -> Result<Batch, String> {
        if self.0.is_none() {
            self.0 = Some(Worker::start().map_err(|e| e.to_string())?);
        }
        self.0
            .as_mut()
            .unwrap()
            .submit(claims)
            .map_err(|e| e.to_string())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn one_contract_receipt_for_a_thousand_quotas() {
    use tessera::verification::Session;
    let mut library = tessera::Library::default();
    let goal = include_str!("../examples/smallest-three.spec");
    library
        .add(
            "low",
            &format!(
                "{}\nlow(k, xs) ← xs → sort → take k",
                goal.replace('3', "k")
            ),
        )
        .unwrap();
    let mut session = Session::new(LeanBackend::default());
    let initial = session.certify(&library).unwrap();
    assert_eq!(initial.checked, 1);
    assert_eq!(
        initial.receipts[0].evidence.rule,
        "StableTop.selection_contract"
    );
    let mut times = vec![];
    // Above the bounded-sort threshold there is no quota-specific rewrite.
    // Parse concrete programs directly; spec's finite witness cap is separate.
    for k in 17..1017 {
        let source = format!(
            "{}\nf(xs) ← xs → sort → take {k}",
            goal.replace('3', &k.to_string())
        );
        let graph = tessera::parse(&source).unwrap();
        let start = std::time::Instant::now();
        let report = session.check(&graph).unwrap();
        times.push(start.elapsed());
        assert_eq!(
            (report.checked, report.retained, report.sites.len()),
            (0, 1, 0)
        );
        assert_eq!(report.contracts[0].quota, Some(k));
        assert_eq!(report.receipts[0].issued_on, 1);
    }
    times.sort();
    println!(
        "First contract certification {:?}; 1000 retained; median session check {:?}",
        initial.elapsed,
        (times[499] + times[500]) / 2
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn independently_check_candidate_and_reference() {
    use tessera::verification::Ranking;
    let reference = Ranking {
        descending: true,
        k: 3,
    };
    let mut backend = LeanBackend::default();
    for largest in [false, true] {
        for flip in [false, true] {
            let claim = |promises_largest, descending| Claim::SelectionContract {
                largest,
                flip,
                promises_largest,
                descending,
            };
            let good = claim(largest, largest ^ flip);
            for bad in [
                claim(!largest, largest ^ flip),
                claim(largest, !(largest ^ flip)),
            ] {
                let err = backend.check(&[good, bad]).unwrap_err();
                assert!(err.to_lowercase().contains("type mismatch"), "{err}");
            }
            let proof = backend.check(&[good]).unwrap();
            assert_eq!(proof[&good].rule, "StableTop.selection_contract");
            assert!(!proof[&good].axioms.is_empty());
        }
    }
    for candidate in [
        Ranking {
            descending: false,
            ..reference
        },
        Ranking { k: 2, ..reference },
    ] {
        let err = backend
            .check(&[Claim::StablePrefix {
                reference,
                candidate,
            }])
            .err()
            .unwrap();
        assert!(err.to_lowercase().contains("type mismatch"), "{err}");
    }
    let evidence = backend
        .check(&[Claim::StablePrefix {
            reference,
            candidate: reference,
        }])
        .unwrap();
    let evidence = evidence.values().next().unwrap();
    assert!(evidence.checker.starts_with("Lean "));
    assert!(evidence.axioms.iter().any(|x| x == "Quot.sound"));
    use tessera::verification::VectorOp;
    for op in [VectorOp::Sort, VectorOp::Reverse, VectorOp::Positive] {
        let err = backend
            .check(&[Claim::VectorPrefix { op, k: 3, limit: 2 }])
            .unwrap_err();
        assert!(err.to_lowercase().contains("type mismatch"), "{err}");
    }
    let graph = tessera::parse(include_str!("../examples/prefixes.tes")).unwrap();
    let sites = graph.obligations();
    let evidence = backend
        .check(&sites.iter().map(|s| s.claim).collect::<Vec<_>>())
        .unwrap();
    assert_eq!(evidence.len(), 4);
    for (site, rule) in sites.iter().zip([
        "StableTop.correct",
        "StableTop.smallest_correct",
        "StableTop.reverse_correct",
        "StableTop.positive_correct",
    ]) {
        assert_eq!(evidence[&site.claim].rule, rule);
    }
}
