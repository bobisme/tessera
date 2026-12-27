use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::{env, fs, path::PathBuf};
use tessera::verification::{
    Backend, Batch, Claim, Evidence,
    lean::{example, theorem},
};
mod cache;
mod tool_identity;
#[cfg(test)]
include!("../tests/support/contract.rs");
#[cfg(test)]
mod direct;
#[cfg(unix)]
pub mod managed;

pub(crate) const CHECKER: &str = "Lean 4.36.0";
pub(crate) const ALLOWED_AXIOMS: &[&str] = &["propext", "Quot.sound", "Classical.choice"];

pub(crate) fn allowed_axioms(axioms: &[String]) -> bool {
    axioms
        .iter()
        .all(|dep| ALLOWED_AXIOMS.contains(&dep.as_str()))
}

fn lean() -> PathBuf {
    if let Some(path) = env::var_os("TESSERA_LEAN") {
        return path.into();
    }
    if let Ok(out) = Command::new("mise").args(["where", "lean@4.36.0"]).output()
        && out.status.success()
    {
        return PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("bin/lean");
    }
    env::var_os("PATH")
        .and_then(|paths| {
            env::split_paths(&paths)
                .map(|p| p.join("lean"))
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| "lean".into())
}

pub struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    _dir: tempfile::TempDir,
}

impl Worker {
    #[cfg(test)]
    pub fn start() -> io::Result<Self> {
        Self::start_with(&lean(), None)
    }
    fn start_with(bin: &std::path::Path, cache: Option<&cache::Cache>) -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("StableTop.lean"),
            include_str!("../verification/StableTop.lean"),
        )?;
        fs::write(
            dir.path().join("Worker.lean"),
            include_str!("../verification/Worker.lean"),
        )?;
        // Worker.lean calls findSysroot; a plain `lean` on PATH may be a
        // different version or an unconfigured toolchain shim.
        let prefix = Command::new(bin).arg("--print-prefix").output()?;
        if !prefix.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&prefix.stderr).into_owned(),
            ));
        }
        let root = String::from_utf8_lossy(&prefix.stdout);
        let command = || {
            let mut cmd = Command::new(bin);
            cmd.current_dir(dir.path())
                .env("LEAN_PATH", dir.path())
                .env("LEAN_SYSROOT", root.trim());
            cmd
        };
        let module = dir.path().join("StableTop.olean");
        if let Some(bytes) = cache.and_then(cache::Cache::module) {
            fs::write(&module, bytes)?;
        } else {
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
            if let Some(cache) = cache
                && let Err(err) = cache.publish_module(&module)
            {
                eprintln!("Cannot cache compiled Lean library: {err}");
            }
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

    #[cfg(test)]
    fn submit(&mut self, claims: &[Claim]) -> io::Result<Batch> {
        Self::verify(claims, |body| self.elaborate(body))
    }

    fn verify(
        claims: &[Claim],
        elaborate: impl FnOnce(&str) -> io::Result<serde_json::Value>,
    ) -> io::Result<Batch> {
        // Only the compiler generates commands; never send the .tes source.
        if claims.is_empty() {
            return Err(io::Error::other("missing Lean obligations"));
        }
        let mut body = String::from("open StableTop\n");
        let mut composed = 0;
        let mut keys = Vec::new();
        for &claim in claims {
            if claim.is_projection()
                || matches!(
                    claim,
                    Claim::Composed(_) | Claim::FrequencyContract { .. } | Claim::SharedFrequency
                )
            {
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
        let reply = elaborate(&body)?;
        let version = reply["version"]
            .as_str()
            .ok_or_else(|| io::Error::other("missing checker version"))?;
        let mut batch = Batch::new();
        for (&claim, key) in claims.iter().zip(keys) {
            let rule = theorem(claim);
            let axioms: Vec<String> = serde_json::from_value(reply["rules"][&key].clone())?;
            if !allowed_axioms(&axioms) {
                return Err(io::Error::other(format!(
                    "unexpected {rule} axioms: {axioms:?}"
                )));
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

    fn elaborate(&mut self, body: &str) -> io::Result<serde_json::Value> {
        // Only compiler-generated compact arrays use the data path. Other
        // batches stay quoted JSON strings, including multi-line exports.
        if body.starts_with('[') {
            if body.contains(['\n', '\r']) {
                return Err(io::Error::other("expected one graph request"));
            }
            self.input.write_all(body.as_bytes())?;
        } else {
            serde_json::to_writer(&mut self.input, body)?;
        }
        self.input.write_all(b"\n")?;
        self.input.flush()?;
        let mut line = String::new();
        if self.output.read_line(&mut line)? == 0 {
            return Err(io::Error::other("worker stopped without a verdict"));
        }
        let reply: serde_json::Value = serde_json::from_str(&line)?;
        if reply["ok"] == false && reply["pairRejected"] == true {
            return Err(io::Error::other(PairRejected));
        }
        if reply["ok"] != true
            || !reply["diagnostics"].is_array()
            || reply["direct"] != body.starts_with('[')
        {
            return Err(io::Error::other(format!(
                "Lean did not confirm the proof: {reply}"
            )));
        }
        Ok(reply)
    }
}

#[derive(Debug)]
struct PairRejected;
impl std::fmt::Display for PairRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Lean did not confirm graph equivalence")
    }
}
impl std::error::Error for PairRejected {}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn incremental_selection_edits() {
    let graph = |header: &str| tessera::synthesize(header).unwrap().graph;
    let mut backend = LeanBackend::default();
    let header = contract!("../examples/specs/frequency-summary.tes");
    let both = graph(header);
    assert_eq!(backend.certify_selection(&both).unwrap(), (0, 2));
    let renamed = graph(&header.replace("rare", "other").replace('3', "5"));
    assert_eq!(backend.certify_selection(&renamed).unwrap(), (2, 2));
    let joint = graph(contract!("../examples/specs/top-three-seven.tes"));
    assert_eq!(backend.certify_selection(&joint).unwrap(), (1, 1));
    let mixed = format!(
        "requires input length ≥ 3\n{}\nensures small length = 3\nensures small smallest-of input\nensures small nondecreasing",
        contract!("../examples/specs/frequent-three.tes")
    );
    let edited = graph(&mixed);
    let body = edited.incremental_certificate().unwrap();
    // A failed link must not commit the new selection theorem.
    for (old, new) in [
        ("y0.length = 3", "y0.length = 4"),
        ("Flow.sort (", "Flow.reverse ("),
        (
            "Flow.Pick xs y1 3 false false",
            "Flow.Pick xs y1 3 true false",
        ),
    ] {
        assert!(body.contains(old), "{old}");
        let error = backend
            .check_selection(&body.replace(old, new))
            .unwrap_err();
        assert!(error.contains("Lean did not confirm"), "{error}");
    }
    assert_eq!(backend.certify_selection(&edited).unwrap(), (1, 2));
    // A name hit alone is insufficient. A subsequent plain request sees no branches.
    assert!(
        backend
            .check_selection(&body.replace("Flow.sort (", "Flow.reverse ("))
            .is_err()
    );
    let link = body.split_once("-- tessera:link\n").unwrap().1;
    assert!(backend.elaborate(link).is_err());
    assert_eq!(backend.certify_selection(&edited).unwrap(), (2, 2));
    let mut full = vec![];
    let mut misses = vec![];
    let mut reused = vec![];
    for k in 3..24 {
        let g = graph(&mixed.replace('3', &k.to_string()));
        for path in [k % 3, (k + 1) % 3, (k + 2) % 3] {
            let start = std::time::Instant::now();
            if path == 0 {
                assert_eq!(backend.certify_selection(&g).unwrap(), (2, 2));
                reused.push(start.elapsed());
            } else if path == 1 {
                // Vary only a comment in each block to force exact-source misses.
                let body = g.incremental_certificate().unwrap().replace(
                    "open StableTop\n",
                    &format!("open StableTop\n-- trial {k}\n"),
                );
                assert_eq!(backend.check_selection(&body).unwrap(), (0, 2));
                misses.push(start.elapsed());
            } else {
                assert_eq!(
                    backend
                        .check_selection(&g.selection_certificate().unwrap())
                        .unwrap(),
                    (0, 0)
                );
                full.push(start.elapsed());
            }
        }
    }
    full.sort();
    misses.sort();
    reused.sort();
    println!(
        "21 quota edits: full {:?}, misses {:?}, reused {:?} median",
        full[10], misses[10], reused[10]
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn selection_checker_trial() {
    let mut backend = LeanBackend::default();
    for (case, header) in [
        (
            "positive",
            contract!("../examples/specs/positive-three.tes"),
        ),
        (
            "projected",
            contract!("../examples/specs/top-three-seven.tes"),
        ),
        (
            "shared",
            contract!("../examples/specs/frequency-summary.tes"),
        ),
    ] {
        let mut times = [vec![], vec![]];
        let mut sizes = [0, 0];
        let seed = tessera::synthesize(header).unwrap().graph;
        backend.certify_selection(&seed).unwrap();
        for i in 0..21 {
            let (from, k) = if case == "projected" {
                ('7', i + 7)
            } else {
                ('3', i + 3)
            };
            let g = tessera::synthesize(&header.replace(from, &k.to_string()))
                .unwrap()
                .graph;
            let scripts = [
                g.incremental_certificate().unwrap(),
                g.checked_certificate().unwrap(),
            ];
            for j in [i % 2, 1 - i % 2] {
                sizes[j] += scripts[j].len();
                let start = std::time::Instant::now();
                let (hits, total) = backend.check_selection(&scripts[j]).unwrap();
                times[j].push(start.elapsed());
                assert_eq!(hits, total);
                assert_eq!(total == 0, j == 1);
            }
        }
        println!(
            "{case}: branch vs checker median {:?}, mean bytes {:?}",
            times.map(|mut ts| {
                ts.sort();
                ts[10]
            }),
            sizes.map(|n| n / 21)
        );
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn selection_checker_mutations() {
    let mut backend = LeanBackend::default();
    let mut count = 0;
    for (header, changes) in [
        (
            contract!("../examples/specs/top-three-seven.tes"),
            &[
                ("(.distinct, 7)", "(.distinct, 6)"),
                ("(.distinct, 7)", "(.input, 7)"),
                (", 3, .frequency true", ", 4, .frequency true"),
                (", 7, .frequency true", ", 7, .frequency false"),
                ("116], 3, .frequency", "117], 3, .frequency"),
                (".take 3 3", ".take 3 8"),
                (".take 3 3", ".take 0 3"),
                (".take 3 3", ".take 3 3, .take 0 99"),
                (".op 0 0 0", ".op 1 0 0"),
                (
                    ", ([101, 120, 116, 101, 110, 100, 101, 100], 7, .frequency true)",
                    "",
                ),
            ][..],
        ),
        (
            contract!("../examples/specs/positive-three.tes"),
            &[
                ("(.positives, 3)", "(.input, 3)"),
                (".pick true false true", ".pick false false true"),
                (".pick true false true", ".pick true true true"),
                (".pick true false true", ".pick true false false"),
            ][..],
        ),
    ] {
        let body = tessera::synthesize(header)
            .unwrap()
            .graph
            .checked_certificate()
            .unwrap();
        backend.check_selection(&body).unwrap();
        for (from, to) in changes {
            assert!(body.contains(from), "{from}");
            // Keep both graph copies in sync so graph equality alone cannot
            // catch a change to the reference computation.
            let bad = body.replace(from, to);
            let graph = bad.split_once("theorem tesseraProof1").unwrap().0;
            backend.elaborate(graph).unwrap();
            let err = backend.check_selection(&bad).unwrap_err();
            assert!(
                err.contains("Lean did not confirm")
                    && !err.contains("heartbeats")
                    && !err.contains("recursion depth"),
                "{err}"
            );
            count += 1;
        }
        backend.check_selection(&body).unwrap();
    }
    // Taking the first three of a reversed seven selects different values
    // from reversing the smallest three. Both graphs are safe to optimize.
    let projected=tessera::parse("requires input length ≥ 7\nensures result length = 3\nensures result smallest-of input\nensures result nonincreasing\nf(x) ← x → sort → take 7 → take 3 → reverse").unwrap();
    let valid = projected.checked_certificate().unwrap();
    backend.check_selection(&valid).unwrap();
    let reordered = valid.replace(".take 2 3, .full .rev 3", ".full .rev 2, .take 3 3");
    assert_ne!(valid, reordered);
    backend
        .elaborate(reordered.split_once("theorem tesseraProof1").unwrap().0)
        .unwrap();
    let error = backend.check_selection(&reordered).unwrap_err();
    assert!(error.contains("Graph.Selection.verify"), "{error}");
    count += 1;
    println!("{count} contract mutations rejected with valid graph equivalence");
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn certified_synthesis_links() {
    let mut backend = LeanBackend::default();
    let joint = tessera::synthesize(contract!("../examples/specs/top-three-seven.tes"))
        .unwrap()
        .graph;
    backend.certify_selection(&joint).unwrap();
    backend
        .check_selection(&joint.checked_certificate().unwrap())
        .unwrap();
    let mut times = vec![];
    let mut headers = vec![contract!("../examples/specs/frequency-summary.tes").to_owned()];
    for k in [2, 16, 17] {
        for (bound, base) in [("length", "input"), ("positive-count", "positive-input")] {
            for side in ["smallest", "largest"] {
                for order in ["nondecreasing", "nonincreasing"] {
                    headers.push(format!("requires input {bound} ≥ {k}\nensures result length = {k}\nensures result {side}-of {base}\nensures result {order}"));
                }
            }
        }
    }
    for header in headers {
        let graph = tessera::synthesize(&header).unwrap().graph;
        let start = std::time::Instant::now();
        backend
            .certify_selection(&graph)
            .unwrap_or_else(|e| panic!("{header}: {e}"));
        times.push(start.elapsed());
        backend
            .check_selection(&graph.checked_certificate().unwrap())
            .unwrap();
    }
    let body = joint.incremental_certificate().unwrap();
    let (lemma, goal) = body.split_once("theorem tesseraProof1").unwrap();
    let changes = [
        ("7 ≤ (firstKeys xs).length", "6 ≤ (firstKeys xs).length"),
        (".limit (.keys true) 1 7", ".limit (.keys true) 1 3"),
        (".take 3 3", ".take 2 3"),
        ("y0.length = 3", "y0.length = 4"),
        ("FrequencyResult true xs y1", "FrequencyResult false xs y1"),
        (".vec y0", ".vec y1"),
        ("116], .vec y0", "117], .vec y0"),
        ("⟨v4, v3", "⟨v3, v4"),
    ];
    for (from, to) in changes {
        assert!(goal.contains(from), "{from}");
        let altered = format!("{lemma}theorem tesseraProof1{}", goal.replacen(from, to, 1));
        let error = backend.elaborate(&altered).unwrap_err().to_string();
        assert!(
            error.contains("Lean did not confirm") && !error.contains("heartbeats"),
            "{error}"
        );
    }
    backend.certify_selection(&joint).unwrap();
    times.sort();
    println!(
        "{} synthesized graphs, {} rejected edits, median warm {:?}",
        times.len() + 1,
        changes.len(),
        times[times.len() / 2]
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn graph_checker_trial() {
    let mut backend = LeanBackend::default();
    let header = contract!("../examples/specs/top-three-seven.tes");
    let seed = tessera::synthesize(header).unwrap().graph;
    backend.certify_selection(&seed).unwrap();
    // Swap only the equivalence proof; the branch terms, graph statement,
    // trace, result witnesses and entry promises stay byte-identical.
    for (label, pairs) in [("short", 21), ("wide", 11), ("synthesis", 21)] {
        let mut times = [vec![], vec![]];
        let mut sizes = [0, 0];
        for i in 0..pairs {
            let k = i + 3;
            let graph = match label {
                "short" => tessera::parse(&format!("f(x) ← x → sort → take {k}")).unwrap(),
                "wide" => {
                    let fields = (0..12)
                        .map(|n| format!("field{n}: x → sort → take {}", k + n))
                        .collect::<Vec<_>>();
                    tessera::parse(&format!("f(x) ← ⟨{}⟩", fields.join(" ∥ "))).unwrap()
                }
                _ => {
                    tessera::synthesize(&header.replace('7', &(k + 4).to_string()))
                        .unwrap()
                        .graph
                }
            };
            let old = graph.tactic_certificate();
            let new = graph.certificate();
            assert_eq!(
                old.split_once(" := ").unwrap().0,
                new.split_once(" := ").unwrap().0
            );
            let scripts = if label == "synthesis" {
                let source = graph.incremental_certificate().unwrap();
                assert!(source.contains(&new));
                [source.replacen(&new, &old, 1), source]
            } else {
                [old, new]
            };
            for index in [i % 2, 1 - i % 2] {
                let script = &scripts[index];
                sizes[index] += script.len();
                let start = std::time::Instant::now();
                if label == "synthesis" {
                    assert_eq!(backend.check_selection(script).unwrap(), (1, 1));
                } else {
                    let reply = backend.elaborate(script).unwrap();
                    let deps: Vec<String> =
                        serde_json::from_value(reply["rules"]["tesseraProof0"].clone()).unwrap();
                    assert!(allowed_axioms(&deps));
                }
                times[index].push(start.elapsed());
            }
        }
        let medians = times.map(|mut t| {
            t.sort();
            t[pairs / 2]
        });
        println!(
            "{label} ({pairs} pairs): tactics vs checker {medians:?}; mean bytes {:?}",
            sizes.map(|s| s / pairs)
        );
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn graph_certificates_and_mutations() {
    let mut backend = LeanBackend::default();
    let mut graphs = 0;
    let mut sites = 0;
    let mut times = vec![];
    for source in [
        include_str!("../examples/day1.tes"),
        include_str!("../examples/prefixes.tes"),
        include_str!("../examples/stats.tes"),
        "f(xs) ← xs",
        "f(xs) ← xs → sort → take(2) → reverse → take(1)",
        "f(x) ← r ← x → sort ⟨a: r → take 2 ∥ b: x + r⟩",
        "f(x) ← r ← x → sort ⟨a: r → take 2 ∥ b: r⟩",
        "f(x) ← r ← x → sort ⟨a: r → take 2 ∥ b: r → take 3⟩",
    ] {
        let graph = tessera::parse(source).unwrap();
        backend.certify_graph(&graph).unwrap();
        graphs += 1;
        sites += graph.obligations().len();
    }
    for header in [
        contract!("../examples/specs/top-three-seven.tes"),
        contract!("../examples/specs/frequency-summary.tes"),
    ] {
        let graph = tessera::synthesize(header).unwrap().graph;
        backend.certify_graph(&graph).unwrap();
        sites += graph.obligations().len();
        graphs += 1;
    }
    for stage in [
        "sort",
        "reverse",
        "positive",
        "frequencies → keysByCount(asc)",
        "frequencies → keysByCount(desc)",
    ] {
        for k in [0, 1, 3, 16, 17] {
            let graph = tessera::parse(&format!("f(x) ← x → {stage} → take {k}")).unwrap();
            let start = std::time::Instant::now();
            backend.certify_graph(&graph).unwrap();
            times.push(start.elapsed());
            sites += graph.obligations().len();
            graphs += 1;
        }
    }
    let worker = backend.worker.as_mut().unwrap();
    let mut rejected = 0;
    let mut reject = |src: String| {
        let err = worker.elaborate(&src).unwrap_err();
        let diagnostic = err.to_string();
        assert!(
            diagnostic.contains("Lean did not confirm")
                && !diagnostic.contains("heartbeats")
                && !diagnostic.contains("recursion depth"),
            "{err}"
        );
        rejected += 1;
    };
    let day = tessera::parse(include_str!("../examples/day1.tes"))
        .unwrap()
        .certificate();
    let (before, after) = day.split_once(" =\n    Graph.run").unwrap();
    for (from, to) in [
        (".limit (.keys true) 1 3", ".limit (.keys false) 1 3"),
        (".limit (.keys true) 1 3", ".limit (.keys true) 1 2"),
        (".limit (.keys true) 1 3", ".limit (.keys true) 0 3"),
        (".take 2 3", ".take 2 4"),
        (".take 5 3", ".take 2 3"),
        (".op 1 3 3", ".op 2 3 3"),
        (".op 1 6 6", ".op 1 6 3"),
        (", .op 1 6 6", ""),
        (".op 1 6 6", ".op 1 6 6, .op 1 6 6"),
        (".limit (.keys true) 1 3", ".limit .rev 1 3"),
        ("116], 4", "116], 7"),
        ("109, 111", "109, 112"),
    ] {
        assert!(after.contains(from));
        reject(format!(
            "{before} =\n    Graph.run{}",
            after.replace(from, to)
        ));
    }
    // Fabricate an unsafe optimization even though Rust declined it. Both
    // sides have the same wiring. Only Lean's rules for the extra read can fail.
    for extra in ["r", "x + r", "r + x", "r → take 3", "r → reverse"] {
        let graph =
            tessera::parse(&format!("f(x) ← r ← x → sort ⟨a: r → take 2 ∥ b: {extra}⟩")).unwrap();
        assert!(graph.obligations().is_empty());
        let source = graph.certificate();
        let (left, right) = source.split_once(" =\n    Graph.run").unwrap();
        let changed = right.replace(".full .sort 0", ".limit .sort 0 2");
        assert_ne!(changed, right);
        reject(format!("{left} =\n    Graph.run{changed}"));
    }
    worker.elaborate(&day).unwrap();
    times.sort();
    println!(
        "{graphs} graphs, {sites} rewrites, {rejected} rejected mutations; median warm check {:?}",
        times[times.len() / 2]
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn projected_prefix_laws() {
    let mut worker = Worker::start().unwrap();
    let mut claims = vec![];
    for descending in [false, true] {
        claims.push(Claim::ProjectedFrequency {
            descending,
            most: descending,
        });
        for filtered in [false, true] {
            claims.push(Claim::ProjectedSort {
                filtered,
                reverse: descending,
            });
        }
    }
    assert_eq!(worker.submit(&claims).unwrap().len(), 6);
    for claim in claims {
        let proof = format!("open StableTop\n{}", example(claim));
        for (from, to) in [("fit : k ≤ cap", "fit : cap ≤ k"), ("h : cap ≤", "h : k ≤")] {
            let err = worker.elaborate(&proof.replace(from, to)).unwrap_err();
            assert!(err.to_string().contains("Lean did not confirm"), "{err}");
        }
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn composed_laws_and_mutations() {
    let mut worker = Worker::start().unwrap();
    let header = contract!("../examples/specs/positive-three.tes");
    let mut claims = vec![];
    for before in [
        "positive → sort",
        "sort → positive",
        "reverse → positive → sort",
        "sort → reverse → positive → reverse",
        "reverse → sort → sort",
    ] {
        for largest in [false, true] {
            for (suffix, descending) in [
                ("", largest),
                (" → reverse", !largest),
                (" → sort", false),
                (" → sort → reverse", true),
            ] {
                let mut target = header.to_owned();
                if !before.contains("positive") {
                    target = target
                        .replace("positive-count", "length")
                        .replace("positive-input", "input");
                }
                if largest {
                    target = target.replace("smallest-of", "largest-of");
                }
                if !descending {
                    target = target.replace("nonincreasing", "nondecreasing");
                }
                let direction = if largest { " → reverse" } else { "" };
                let src = format!("{target}\nf(x) ← x → {before}{direction} → take 3{suffix}");
                let g = tessera::parse(&src).unwrap();
                assert_eq!(g.analyze().safety, tessera::Safety::Safe, "{src}");
                let claim = g.contract_sites()[0].claim;
                assert!(matches!(claim, Claim::Composed(_)));
                claims.push(claim);
            }
        }
    }
    let proofs = worker.submit(&claims).unwrap();
    assert_eq!(proofs.len(), 40);
    assert!(
        proofs
            .values()
            .all(|e| e.axioms.iter().any(|a| a == "Quot.sound"))
    );
    let proof = format!("open StableTop\n{}", example(claims[1]));
    for (from, to) in [
        ("Flow.filter", "Flow.reverse"),
        ("Flow.reversePick", "Flow.sortPick"),
        ("Selects false", "Selects true"),
        ("xs.countP positive", "xs.length"),
        ("Ordered true", "Ordered false"),
    ] {
        assert!(proof.contains(from));
        let err = worker.elaborate(&proof.replace(from, to)).unwrap_err();
        assert!(err.to_string().contains("Lean did not confirm"), "{err}");
    }
    assert_eq!(worker.submit(&claims[..1]).unwrap().len(), 1);
    let shared = format!("open StableTop\n{}", example(Claim::SharedFrequency));
    worker.elaborate(&shared).unwrap();
    for (from, to) in [
        (
            "let rows := frequencyRows xs",
            "let rows := frequencyRows xs.reverse",
        ),
        ("FrequencyResult q.1", "FrequencyResult (!q.1)"),
    ] {
        assert!(shared.contains(from));
        let err = worker.elaborate(&shared.replace(from, to)).unwrap_err();
        assert!(
            err.to_string().to_lowercase().contains("type mismatch"),
            "{err}"
        );
    }
}

#[derive(Default)]
pub struct LeanBackend {
    #[cfg(unix)]
    managed: bool,
    worker: Option<Worker>,
    bin: Option<PathBuf>,
    directory: Option<PathBuf>,
    cache: Option<cache::Cache>,
    fresh: bool,
    hits: std::collections::BTreeMap<Claim, String>,
}

impl LeanBackend {
    pub(crate) fn for_ci() -> io::Result<(Self, String)> {
        let bin = fs::canonicalize(lean())?;
        let identity = tool_identity::identify(&bin)?;
        Ok((
            Self {
                bin: Some(bin),
                ..Self::default()
            },
            identity,
        ))
    }

    fn initialize(&mut self) {
        let bin = self.bin.get_or_insert_with(lean);
        if let Some(dir) = self.directory.take() {
            match cache::Cache::open(dir, bin) {
                Ok(cache) => self.cache = Some(cache),
                Err(e) => eprintln!("Proof cache unavailable ({e}); checking with Lean."),
            }
        }
    }

    fn elaborate(&mut self, body: &str) -> io::Result<serde_json::Value> {
        #[cfg(unix)]
        if self.managed
            && let Some(cache) = &self.cache
        {
            match managed::request(cache, body) {
                Ok(verdict) => return verdict,
                Err(err) => {
                    self.managed = false;
                    eprintln!("Shared Lean worker unavailable ({err}); using local worker.");
                }
            }
        }
        if self.worker.is_none() {
            let modules = if self.fresh {
                None
            } else {
                self.cache.as_ref()
            };
            self.worker = Some(Worker::start_with(self.bin.as_ref().unwrap(), modules)?);
        }
        self.worker.as_mut().unwrap().elaborate(body)
    }

    // A graph theorem binds concrete slots and outputs. Never look it up
    // under a reusable, location-independent operation receipt.
    pub fn certify_graph(&mut self, graph: &tessera::Graph) -> io::Result<Vec<String>> {
        self.graph_verdict(&graph.graph_request(), false)
    }

    pub fn certify_pair(&mut self, body: &str) -> io::Result<Option<Vec<String>>> {
        match self.graph_verdict(body, true) {
            Err(e) if e.get_ref().is_some_and(|cause| cause.is::<PairRejected>()) => Ok(None),
            other => other.map(Some),
        }
    }

    fn graph_verdict(&mut self, body: &str, pair: bool) -> io::Result<Vec<String>> {
        self.initialize();
        let reply = self.elaborate(body)?;
        let deps: Vec<String> = serde_json::from_value(reply["rules"]["tesseraProof0"].clone())?;
        if reply["direct"] != true
            || reply["pair"] != pair
            || reply["version"] != "4.36.0"
            || !allowed_axioms(&deps)
        {
            return Err(io::Error::other(
                "unexpected Lean version or graph theorem axioms",
            ));
        }
        Ok(deps)
    }

    pub fn verify_contract(&mut self, graph: &tessera::Graph) -> Result<(), String> {
        if graph.is_report() || graph.is_quantile() {
            self.check_selection(&graph.contract_request()?).map(|_| ())
        } else {
            self.verify_selection(graph)
        }
    }

    pub fn verify_selection(&mut self, graph: &tessera::Graph) -> Result<(), String> {
        self.check_selection(&graph.selection_request()?)
            .map(|_| ())
    }

    pub fn certify_selection(&mut self, graph: &tessera::Graph) -> Result<(u64, u64), String> {
        let body = graph.incremental_certificate()?;
        self.check_selection(&body)
    }

    fn check_selection(&mut self, body: &str) -> Result<(u64, u64), String> {
        self.initialize();
        let reply = self.elaborate(body).map_err(|e| e.to_string())?;
        if reply["direct"] != body.starts_with('[')
            || (body.starts_with('[') && reply["report"] != body.ends_with("\"report\"]"))
            || (body.starts_with('[') && reply["quantile"] != body.ends_with("\"quantile\"]"))
        {
            return Err("unexpected certificate path".into());
        }
        for name in ["tesseraProof0", "tesseraProof1"] {
            let deps: Vec<String> = serde_json::from_value(reply["rules"][name].clone())
                .map_err(|_| format!("missing dependencies for {name}"))?;
            if reply["version"] != "4.36.0" || !allowed_axioms(&deps) {
                return Err(format!("unexpected Lean version or axioms for {name}"));
            }
        }
        let hits = reply["reused"].as_u64().ok_or("missing reuse count")?;
        let total = reply["branches"].as_u64().ok_or("missing branch count")?;
        if hits > total || total != body.matches("-- tessera:branch ").count() as u64 {
            return Err("inconsistent branch counts".into());
        }
        Ok((hits, total))
    }

    pub fn persistent(fresh: bool) -> Self {
        Self {
            #[cfg(unix)]
            managed: !fresh && env::var_os("TESSERA_WORKER").is_none_or(|v| v != "local"),
            directory: cache::directory(),
            fresh,
            ..Self::default()
        }
    }
}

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
    fn cached_id(&self, claim: Claim) -> Option<String> {
        self.hits.get(&claim).cloned()
    }

    fn check(&mut self, claims: &[Claim]) -> Result<Batch, String> {
        self.initialize();
        self.hits.clear();
        let mut batch = Batch::new();
        let mut missing = vec![];
        for &claim in claims {
            if !self.fresh
                && let Some(cache) = &self.cache
                && let Some(e) = cache.load(claim)
            {
                batch.insert(claim, e);
                self.hits.insert(claim, cache.id(claim));
            } else {
                missing.push(claim);
            }
        }
        if !missing.is_empty() {
            let checked =
                Worker::verify(&missing, |body| self.elaborate(body)).map_err(|e| e.to_string())?;
            // Worker validates every axiom list before any publication.
            if let Some(cache) = &self.cache {
                for (&claim, e) in &checked {
                    if let Err(err) = cache.save(claim, e) {
                        eprintln!("Cannot save Lean receipt: {err}");
                    }
                }
            }
            batch.extend(checked);
        }
        Ok(batch)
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
    let goal = contract!("../examples/specs/smallest-three.tes");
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
#[cfg(unix)]
fn failed_mixed_batch_publishes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let new = || LeanBackend {
        directory: Some(tmp.path().join("cache")),
        ..Default::default()
    };
    let good = Claim::FrequencyContract {
        descending: true,
        most: true,
    };
    let bad = Claim::FrequencyContract {
        descending: true,
        most: false,
    };
    let hit = Claim::SharedFrequency;
    new().check(&[hit]).unwrap();
    let mut mixed = new();
    assert!(
        mixed
            .check(&[hit, good, bad])
            .unwrap_err()
            .contains("type mismatch")
    );
    let cache = mixed.cache.as_ref().unwrap();
    assert!(cache.load(good).is_none() && cache.load(bad).is_none());
    let mut warm = new();
    warm.check(&[hit]).unwrap();
    assert!(warm.worker.is_none() && warm.cached_id(hit).is_some());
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
    for descending in [false, true] {
        let good = Claim::FrequencyContract {
            descending,
            most: descending,
        };
        let bad = Claim::FrequencyContract {
            descending,
            most: !descending,
        };
        let err = backend.check(&[good, bad]).unwrap_err();
        assert!(err.to_lowercase().contains("type mismatch"), "{err}");
        assert_eq!(
            backend.check(&[good]).unwrap()[&good].rule,
            "composed frequency proof"
        );
    }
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
