use super::*;
use serde_json::{Value, json};
use std::time::Instant;

const JOINT: &str = include_str!("../../examples/top-three-seven.spec");
const POSITIVE: &str = include_str!("../../examples/positive-three.spec");
const SHARED: &str = include_str!("../../examples/frequency-summary.spec");

fn data(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn direct_propositions() {
    let worker = Worker::start().unwrap();
    let dir = worker._dir.path();
    let mut cases = vec![];
    for program in [
        include_str!("../../examples/day1.tes"),
        include_str!("../../examples/prefixes.tes"),
        include_str!("../../examples/stats.tes"),
        "f(x) ← x",
        "f(x) ← x → take 0",
        "f(x) ← x → sort → take 17",
        "f(x) ← x + x",
    ] {
        let g = tessera::parse(program).unwrap();
        cases.push(json!([data(&g.graph_request()), g.certificate(), true]));
    }
    for header in [
        JOINT,
        POSITIVE,
        SHARED,
        include_str!("../../examples/smallest-seven.spec"),
    ] {
        let g = tessera::synthesize(header).unwrap().graph;
        cases.push(json!([
            data(&g.selection_request().unwrap()),
            g.checked_certificate().unwrap(),
            true
        ]));
    }
    // Both proofs remain valid when the admission bound is strengthened,
    // yet a comparison of just the graph or axiom list would miss the change.
    let g = tessera::synthesize(JOINT).unwrap().graph;
    let mut changed = data(&g.selection_request().unwrap());
    changed[3][0][1] = json!(8);
    cases.push(json!([changed, g.checked_certificate().unwrap(), false]));
    fs::write(dir.join("cases.json"), serde_json::to_vec(&cases).unwrap()).unwrap();
    fs::write(
        dir.join("Compare.lean"),
        include_str!("../../verification/Compare.lean"),
    )
    .unwrap();
    for args in [
        &["-o", "Worker.olean", "Worker.lean"][..],
        &["Compare.lean"],
    ] {
        let out = Command::new(lean())
            .current_dir(dir)
            .env("LEAN_PATH", dir)
            .arg("-DwarningAsError=true")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn direct_rejections() {
    let mut backend = LeanBackend::default();
    let g = tessera::synthesize(JOINT).unwrap().graph;
    backend.verify_selection(&g).unwrap();
    let valid = data(&g.selection_request().unwrap());
    let mut cases = vec![];
    for (pointer, value, why) in [
        ("/2/1/3", json!(6), "kernel rejected tesseraProof0"),
        ("/2/1/1", json!(false), "kernel rejected tesseraProof0"),
        ("/2/3/1", json!(0), "kernel rejected tesseraProof0"),
        ("/3/0/1", json!(6), "kernel rejected tesseraProof1"),
        (
            "/4/0/0",
            json!("different"),
            "kernel rejected tesseraProof1",
        ),
        ("/4/1/3", json!(false), "kernel rejected tesseraProof1"),
        ("/4", json!([]), "kernel rejected tesseraProof1"),
        ("/2/1/1", json!("other"), "invalid producer"),
        ("/2/1", json!(["limit", true, 1]), "invalid node"),
        ("/3/0/0", json!("unknown"), "invalid bound"),
        ("/4/0/2", json!("bad"), "invalid goal"),
        ("/0/0/0", json!(42), "invalid field"),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        cases.push((bad.to_string(), why));
    }
    cases.push(("[]".into(), "invalid graph request"));
    cases.push(("[".into(), "invalid worker request"));
    for (bad, why) in cases {
        let err = backend.check_selection(&bad).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
    // A graph-only reply cannot stand in for a selection theorem.
    assert!(
        backend
            .check_selection(&g.graph_request())
            .unwrap_err()
            .contains("tesseraProof1")
    );
    assert!(backend.elaborate("example := tesseraProof0").is_err());
    backend.verify_selection(&g).unwrap();
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn direct_replay_trial() {
    let mut backend = LeanBackend::default();
    backend
        .verify_selection(&tessera::synthesize(JOINT).unwrap().graph)
        .unwrap();
    for (case, header) in [
        ("graph", None),
        ("positive", Some(POSITIVE)),
        ("projected", Some(JOINT)),
        ("shared", Some(SHARED)),
    ] {
        let mut times = [vec![], vec![]];
        let mut sizes = [0, 0];
        for i in 0..21 {
            let g = if let Some(h) = header {
                let (old, k) = if h == JOINT {
                    ('7', i + 7)
                } else {
                    ('3', i + 3)
                };
                tessera::synthesize(&h.replace(old, &k.to_string()))
                    .unwrap()
                    .graph
            } else {
                tessera::parse(&format!("f(x) ← x → sort → take {}", i + 3)).unwrap()
            };
            let requests = if header.is_some() {
                [
                    g.checked_certificate().unwrap(),
                    g.selection_request().unwrap(),
                ]
            } else {
                [g.certificate(), g.graph_request()]
            };
            let mut first = None;
            for j in [i % 2, 1 - i % 2] {
                sizes[j] += requests[j].len();
                let start = Instant::now();
                let reply = backend.elaborate(&requests[j]).unwrap();
                assert_eq!(reply["direct"], j == 1);
                assert_eq!(reply["version"], "4.36.0");
                for n in 0..=usize::from(header.is_some()) {
                    let deps: Vec<String> =
                        serde_json::from_value(reply["rules"][format!("tesseraProof{n}")].clone())
                            .unwrap();
                    assert!(allowed_axioms(&deps));
                }
                times[j].push(start.elapsed());
                if let Some(previous) = first {
                    assert_eq!(reply["rules"], previous);
                }
                first = Some(reply["rules"].clone());
            }
        }
        println!(
            "{case}: source vs direct medians {:?}, mean bytes {:?}",
            times.map(|mut t| {
                t.sort();
                t[10]
            }),
            sizes.map(|n| n / 21)
        );
    }
}
