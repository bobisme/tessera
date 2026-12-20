use super::*;

const HEADER: &str = "requires input length ≥ 2\nensures result length = 2";

#[test]
fn read_only_questions_and_unmatched_answers() {
    let mut c = Client::start("serve", false);
    let a = c.call("tessera/refine", json!({"spec":HEADER}));
    assert_eq!(
        a["original"],
        c.call("tessera/spec", json!({"spec":HEADER}))
    );
    assert_eq!(a["status"], "question");
    assert_eq!(a["generated"], 4);
    assert_eq!(a["question"]["input"], json!([0, 1, 2]));
    assert_eq!(a["question"]["answers"].as_array().unwrap().len(), 4);
    let unmatched = c.call(
        "tessera/refine",
        json!({"spec":HEADER,
        "examples":[{"input":[0,1,2],"output":[0,2]}]}),
    );
    assert_eq!(unmatched["status"], "noMatch");
    assert_eq!(unmatched["options"], json!([]));
    assert_eq!(unmatched["original"], a["original"]);
    for bad in [
        json!(null),
        json!([{}]),
        json!([{"input":[0],"output":[0,0]}]),
        json!([{"input":[0,1],"output":[1,2]},{"input":[0,1],"output":[2,1]}]),
    ] {
        assert!(
            c.rpc("tessera/refine", json!({"spec":HEADER,"examples":bad}))
                .get("error")
                .is_some()
        );
    }
    assert_eq!(c.call("tessera/refine", json!({"spec":HEADER})), a);
    assert_eq!(
        c.call("tessera/open", json!({"text":"f(x) ← x"}))["revision"],
        1
    );
    c.finish();
}

#[test]
fn distinguish_inconclusive_from_complete() {
    let mut c = Client::start("serve", false);
    for (spec, status) in [
        ("ensures result length = 999", "inconclusive"),
        (
            "ensures result nonempty\nensures result length = 0",
            "noOutput",
        ),
        (
            include_str!("../../examples/specs/frequent-three.tes"),
            "complete",
        ),
    ] {
        let r = c.call("tessera/refine", json!({"spec":spec}));
        assert_eq!(r["status"], status);
        assert_eq!(r["question"], Value::Null);
        assert_eq!(r["options"], json!([]));
    }
    let r = c.call(
        "tessera/refine",
        json!({"spec":include_str!("../../examples/specs/smallest-pair.tes")}),
    );
    for opt in r["options"].as_array().unwrap() {
        assert!(
            opt["spec"]
                .as_str()
                .unwrap()
                .contains("submultiset-of input")
        );
        assert_eq!(opt["selectionEligible"], false);
    }
    c.finish();
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn answer_then_explicitly_certify() {
    let mut c = Client::start("serve", true);
    let mut times = vec![];
    for k in 2..=32 {
        let spec = HEADER.replace('2', &k.to_string());
        let start = Instant::now();
        let r = c.call("tessera/refine", json!({"spec":spec}));
        times.push(start.elapsed());
        assert_eq!(r["question"]["answers"].as_array().unwrap().len(), 4);
    }
    times.sort();
    println!(
        "31 refinement requests: median {:?}, p95 {:?}",
        times[15], times[29]
    );
    let mut id = 0;
    for spec in [
        HEADER,
        "requires input distinct-count ≥ 3\nensures result length = 3\nensures result ties-by-first-occurrence",
    ] {
        let r = c.call("tessera/refine", json!({"spec":spec}));
        let xs = &r["question"]["input"];
        for a in r["question"]["answers"].as_array().unwrap() {
            let choice = c.call(
                "tessera/refine",
                json!({"spec":spec,"examples":[{"input":xs,"output":a["output"]}]}),
            );
            assert_eq!(choice["status"], "candidate");
            assert_eq!(choice["original"], r["original"]);
            let opt = &choice["options"][0];
            assert_eq!(opt["selectionEligible"], true);
            let program = c.call(
                "tessera/synthesize",
                json!({"spec":opt["spec"],"certify":"selection"}),
            );
            id += 1;
            assert_eq!(program["revision"], id);
            assert_eq!(program["text"], opt["text"]);
            assert_eq!(program["selectionCertified"], true);
            let output = c.call("tessera/run", json!({"revision":id,"input":xs}));
            assert_eq!(output["fields"][0][1], a["output"]);
        }
    }
    c.finish();
}
