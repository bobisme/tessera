use super::*;

const METHOD: &str = "tessera/program";
const OPEN: &str = include_str!("../../examples/specs/shortlist.tes");

fn resume(r: &Value, action: &str) -> Value {
    json!({"job":r["job"],"turn":r["turn"],"action":action})
}

// Competing cold Lean workers can exhaust the turn budget before promotion.
// Resume only computation checkpoints; never answer or approve implicitly.
fn finish_computation(c: &mut Client, params: Value) -> Value {
    let mut r = c.call(METHOD, params);
    for _ in 0..3 {
        if r["status"] != "paused" {
            break;
        }
        r = c.call(METHOD, resume(&r, "continue"));
    }
    assert_eq!(r["status"], "done", "{r}");
    r
}

#[test]
fn checkpoints_reject_stale_and_invalid_decisions() {
    let mut c = Client::start("serve", false);
    let start = c.call(METHOD, json!({"spec":OPEN,"budgetMs":0}));
    assert_eq!(start["status"], "paused");
    assert_eq!(start["steps"], 0);
    let q = c.call(METHOD, resume(&start, "continue"));
    assert_eq!(q["field"], "shortlist");
    assert_eq!(
        c.rpc(METHOD, resume(&start, "continue"))["error"]["code"],
        -32021
    );
    assert_eq!(
        c.rpc(METHOD, resume(&q, "approve"))["error"]["code"],
        -32602
    );
    let mut bad = resume(&q, "answer");
    bad["output"] = json!([9]);
    bad["budgetMs"] = json!(0);
    assert!(c.rpc(METHOD, bad).get("error").is_some());
    let mut answer = resume(&q, "answer");
    answer["output"] = q["answers"][0]["output"].clone();
    let review = c.call(METHOD, answer);
    assert_eq!(review["status"], "approval");
    assert_eq!(
        review["additions"],
        json!([
            "ensures shortlist most-frequent-of input",
            "ensures shortlist frequency-nonincreasing"
        ])
    );
    assert!(
        review["spec"].as_str().unwrap().starts_with(
            &tessera::modules::parse("shortlist.tes", OPEN)
                .unwrap()
                .select_spec(None, true)
                .unwrap()
                .header()
                .unwrap()
        )
    );
    let mut edited = resume(&review, "approve");
    edited["spec"] = json!(SPEC);
    assert_eq!(c.rpc(METHOD, edited)["error"]["code"], -32602);
    let mut approve = resume(&review, "approve");
    approve["maxSteps"] = json!(1);
    let paused = c.call(METHOD, approve);
    assert_eq!(paused["next"], "certify");
    assert_eq!(
        c.rpc(METHOD, resume(&paused, "continue"))["error"]["code"],
        -32010
    );
    assert_eq!(
        c.call(METHOD, resume(&paused, "cancel"))["status"],
        "cancelled"
    );
    assert_eq!(
        c.rpc(METHOD, resume(&paused, "continue"))["error"]["code"],
        -32020
    );
    assert_eq!(
        c.call("tessera/open", json!({"text":"f(x) ← x"}))["revision"],
        1
    );
    c.finish();
}

#[test]
fn independent_fields_and_blocked_jobs() {
    let mut c = Client::start("serve", false);
    let both = OPEN
        .lines()
        .filter(|l| !l.contains("extended most") && !l.contains("extended frequency"))
        .collect::<Vec<_>>()
        .join("\n");
    let q = c.call(METHOD, json!({"spec":both}));
    let other = c.call(METHOD, json!({"spec":OPEN}));
    let mut a = resume(&q, "answer");
    a["output"] = q["answers"][1]["output"].clone();
    let q2 = c.call(METHOD, a);
    assert_eq!(q2["field"], "extended");
    assert_eq!(
        c.call(METHOD, resume(&other, "cancel"))["status"],
        "cancelled"
    );
    let mut a = resume(&q2, "answer");
    a["output"] = q2["answers"][0]["output"].clone();
    let review = c.call(METHOD, a);
    assert_eq!(review["additions"].as_array().unwrap().len(), 4);
    assert_eq!(
        review["additions"][0],
        "ensures shortlist least-frequent-of input"
    );
    assert_eq!(
        review["additions"][2],
        "ensures extended most-frequent-of input"
    );
    c.call(METHOD, resume(&review, "cancel"));
    let unsupported = c.call(
        METHOD,
        json!({"spec":include_str!("../../examples/specs/first-three.tes")}),
    );
    assert_eq!(unsupported["reason"], "unsupportedCertification");
    let q = c.call(
        METHOD,
        json!({"spec":"requires input length ≥ 2\nensures result length = 2"}),
    );
    let mut a = resume(&q, "answer");
    a["output"] = json!([0, 2]);
    let r = c.call(METHOD, a);
    assert_eq!(r["reason"], "noMatch");
    assert!(r.get("text").is_none());
    assert_eq!(c.rpc(METHOD, resume(&q, "cancel"))["error"]["code"], -32020);
    c.finish();
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn end_to_end_program() {
    let mut c = Client::start("serve", true);
    let q = c.call(METHOD, json!({"spec":OPEN,"export":true}));
    let mut a = resume(&q, "answer");
    a["output"] = json!([1, 2, 3]);
    let review = c.call(METHOD, a);
    let mut approve = resume(&review, "approve");
    approve["maxSteps"] = json!(2);
    let paused = c.call(METHOD, approve);
    assert_eq!(paused["next"], "optimize");
    assert!(
        c.rpc("tessera/inspectGraph", json!({"revision":1}))
            .get("error")
            .is_some()
    );
    let r = c.call(METHOD, resume(&paused, "continue"));
    assert_eq!(r["status"], "done", "{r}");
    assert_eq!(r["spec"], review["spec"]);
    assert_eq!(r["head"], 2);
    assert_eq!(r["optimization"]["equivalence"]["status"], "equivalent");
    let info = c.call("tessera/inspectGraph", json!({"revision":2}));
    assert_eq!(info["head"], 2);
    assert_eq!(info["selectionCertified"], true);
    assert_eq!(info["text"], r["text"]);
    let output = c.call("tessera/run", json!({"revision":2,"input":q["input"]}));
    assert_eq!(output["fields"][0], json!(["shortlist", [1, 2, 3]]));
    assert_eq!(
        output["fields"][1],
        json!(["extended", [1, 2, 3, 4, 5, 6, 7]])
    );
    assert_eq!(
        c.rpc(METHOD, resume(&paused, "continue"))["error"]["code"],
        -32020
    );
    let base = c.call(METHOD, json!({"spec":SPEC,"maxCandidates":0}));
    assert_eq!(base["revision"], base["baseline"]);
    assert_eq!(base["optimization"]["reason"], "budget");
    assert!(base.get("certificate").is_none());
    let mut times = vec![];
    for k in 6..=16 {
        for small in 1..=3 {
            let spec = OPEN
                .replace('3', &small.to_string())
                .replace('7', &k.to_string());
            let start = Instant::now();
            let q = c.call(METHOD, json!({"spec":spec}));
            let mut a = resume(&q, "answer");
            a["output"] = q["answers"][0]["output"].clone();
            let review = c.call(METHOD, a);
            let result = c.call(METHOD, resume(&review, "approve"));
            times.push(start.elapsed());
            assert_eq!(result["optimization"]["status"], "improved", "{result}");
            assert_eq!(result["optimization"]["after"]["boundedEntries"], k);
        }
    }
    times.sort();
    println!(
        "33 warm three-request programming runs median {:?}, p95 {:?}",
        times[16], times[31]
    );
    c.finish();
    replay(&r);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn arithmetic_report_program() {
    let mut c = Client::start("serve", true);
    let spec = include_str!("../../examples/specs/report.tes");
    let start = c.call(METHOD, json!({"spec":spec,"export":true,"maxSteps":2}));
    assert_eq!(start["next"], "optimize");
    let r = c.call(METHOD, resume(&start, "continue"));
    assert_eq!(r["evidence"]["scope"], "report");
    assert_eq!(r["optimization"]["before"]["nodes"], 16);
    assert_eq!(r["optimization"]["after"]["nodes"], 10);
    assert_eq!(r["optimization"]["equivalence"]["status"], "equivalent");
    let id = &r["revision"];
    let info = c.call("tessera/inspectGraph", json!({"revision":id}));
    assert_eq!(info["reportCertified"], true);
    assert_eq!(info["selectionCertified"], false);
    assert_eq!(info["head"], *id);
    assert!(
        c.rpc(
            "tessera/certify",
            json!({"revision":id,"scope":"selection"})
        )
        .get("error")
        .is_some()
    );
    let cert = c.call("tessera/certify", json!({"revision":id,"scope":"report"}));
    assert_eq!(cert["reused"], true, "{cert}");
    for rev in [id, &r["baseline"]] {
        let result = c.call("tessera/run", json!({"revision":rev,"input":[1,2,3,4,5]}));
        assert_eq!(
            result["fields"],
            json!([
                ["count", 5],
                ["total", 15],
                ["product", 120],
                ["energy", 55],
                ["mean", 3.0],
                ["variance", 2.0]
            ])
        );
        assert!(
            c.rpc(
                "tessera/run",
                json!({"revision":rev,"input":[i64::MAX,1,-1]})
            )
            .get("error")
            .is_some()
        );
    }
    let mut times = vec![];
    for n in 1..=31 {
        let header = spec.replace("nonempty", &format!("length ≥ {n}"));
        let t = Instant::now();
        let done = c.call(METHOD, json!({"spec":header}));
        times.push(t.elapsed());
        assert_eq!(done["optimization"]["status"], "improved");
    }
    times.sort();
    println!(
        "31 warm report programs median {:?}, p95 {:?}",
        times[15], times[29]
    );
    c.finish();
    replay(&r);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn relational_distance_program() {
    let mut c = Client::start("serve", true);
    let header = |source: &str| {
        tessera::modules::parse("report.tes", source)
            .unwrap()
            .select_spec(None, true)
            .unwrap()
            .header()
            .unwrap()
    };
    let spec = format!(
        "{}\n{}\n",
        header(include_str!("../../examples/specs/relations.tes")),
        header(include_str!("../../examples/specs/distance.tes"))
    );
    let bad = spec.replace("average = total ÷ count", "average × count = total");
    let err = c.rpc(METHOD, json!({"spec":bad}));
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .contains("binary64")
    );
    let r = finish_computation(&mut c, json!({"spec":spec,"export":true,"maxSteps":2}));
    assert_eq!(r["baseline"], 1);
    assert_eq!(r["evidence"]["scope"], "report");
    assert!(r["text"].as_str().unwrap().starts_with(&spec));
    let result = c.call(
        "tessera/run",
        json!({"revision":r["revision"],"input":[1,2,3,4,5]}),
    );
    assert_eq!(
        result["fields"],
        json!([
            ["average", 3.0],
            ["count", 5],
            ["total", 15],
            ["energy", 55],
            ["spread", 2.0],
            ["distance", 100]
        ])
    );
    let altered = r["text"]
        .as_str()
        .unwrap()
        .replace("∑i,j (v0[i] - v0[j])²", "sum v0");
    assert_ne!(altered, r["text"]);
    assert!(
        c.rpc("tessera/open", json!({"text":altered,"certify":"report"}))
            .get("error")
            .is_some()
    );
    c.finish();
    replay(&r);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn quantile_intent_and_independent_proof() {
    let mut c = Client::start("serve", true);
    let spec = include_str!("../../examples/specs/median.tes");
    let mut last = Value::Null;
    for (answer, value) in [(0, 4), (1, 6)] {
        let q = c.call(METHOD, json!({"spec":spec,"export":true}));
        assert_eq!(q["input"], json!([0, 1]));
        let mut a = resume(&q, "answer");
        a["output"] = json!([42]);
        assert!(c.rpc(METHOD, a.clone()).get("error").is_some());
        a["output"] = json!([answer]);
        let review = c.call(METHOD, a);
        assert_eq!(review["status"], "approval");
        assert_eq!(review["additions"].as_array().unwrap().len(), 1);
        let r = finish_computation(&mut c, resume(&review, "approve"));
        assert_eq!(r["evidence"]["scope"], "quantile");
        assert_eq!(r["spec"], review["spec"]);
        let result = c.call(
            "tessera/run",
            json!({"revision":r["revision"],"input":[8,2,6,4]}),
        );
        assert_eq!(result["fields"], json!([["result", value]]));
        let info = c.call("tessera/inspectGraph", json!({"revision":r["revision"]}));
        assert_eq!(info["quantileCertified"], true);
        assert_eq!(info["selectionCertified"], false);
        let bad = r["text"].as_str().unwrap().replace("1/2", "1/3");
        assert!(
            c.rpc("tessera/open", json!({"text":bad,"certify":"quantile"}))
                .get("error")
                .is_some()
        );
        last = r;
    }
    c.finish();
    replay(&last);
}

fn replay(r: &Value) {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("lean")
            .current_dir(dir.path())
            .env("LEAN_PATH", dir.path())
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
    };
    std::fs::write(
        dir.path().join("StableTop.lean"),
        include_str!("../../verification/StableTop.lean"),
    )
    .unwrap();
    run(&["-o", "StableTop.olean", "StableTop.lean"]);
    for key in ["certificate", "equivalenceCertificate"] {
        if key == "equivalenceCertificate" && r["revision"] == r["baseline"] {
            continue;
        }
        std::fs::write(dir.path().join("Replay.lean"), r[key].as_str().unwrap()).unwrap();
        run(&["Replay.lean"]);
    }
}
