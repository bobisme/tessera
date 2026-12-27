use super::*;

const RANK: &str = "f(x) ←\n  s ← x → sort\n  ⟨a: s → take(3) b: s → take(7)⟩";

#[test]
fn optimizer_is_fail_closed() {
    let mut c = Client::start("serve", false);
    c.call("tessera/open", json!({"text":RANK}));
    for params in [
        json!({"revision":1,"objective":"runtime"}),
        json!({"revision":1,"objective":"time"}),
        json!({"revision":1,"preserve":"satisfies"}),
        json!({"revision":1,"maxCandidates":33}),
        json!({"revision":1,"budgetMs":-1}),
    ] {
        assert_eq!(c.rpc("tessera/optimize", params)["error"]["code"], -32602);
    }
    for params in [
        json!({"revision":1,"budgetMs":0}),
        json!({"revision":1,"maxCandidates":0}),
    ] {
        let r = c.call("tessera/optimize", params);
        assert_eq!(r["reason"], "budget");
        assert_eq!(r["proofAttempts"], 0);
    }
    assert_eq!(
        c.rpc("tessera/optimize", json!({"revision":1}))["error"]["code"],
        -32010
    );
    let r = c.call(
        "tessera/edit",
        json!({"revision":1,"text":RANK.replace("take(7)","take(20)")}),
    );
    assert_eq!(r["revision"], 2);
    assert_eq!(r["head"], 1);
    let unchanged = c.call("tessera/optimize", json!({"revision":2}));
    assert_eq!(unchanged["reason"], "noImprovement", "{unchanged}");
    let unsupported = format!("requires input distinct\n{RANK}");
    c.call("tessera/open", json!({"text":unsupported}));
    let r = c.call("tessera/optimize", json!({"revision":3}));
    assert_eq!(r["status"], "inconclusive");
    assert_eq!(r["trials"][0]["status"], "unsupportedGuarantees");
    c.finish();
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn optimize_and_promote() {
    let mut c = Client::start("serve", true);
    let base = c.call(
        "tessera/synthesize",
        json!({"spec":SPEC,"strategy":"local"}),
    );
    let result = c.call(
        "tessera/optimize",
        json!({"revision":base["revision"],"preserve":"equivalent"}),
    );
    assert_eq!(result["status"], "improved", "{result}");
    assert_eq!(result["revision"], 2);
    assert_eq!(result["head"], 1);
    assert_eq!(result["after"]["fullRankings"], 0);
    assert_eq!(result["after"]["boundedEntries"], 7);
    assert_eq!(result["certificateScope"], "selection");
    assert_eq!(result["equivalence"]["reused"], false);
    assert_eq!(
        c.call("tessera/optimize", json!({"revision":2}))["status"],
        "unchanged"
    );
    let promoted = c.call(
        "tessera/promote",
        json!({"revision":2,"expectedHead":1,"preserve":"equivalent"}),
    );
    assert_eq!(promoted["equivalence"]["reused"], true);
    assert_eq!(promoted["selectionCertified"], true);
    let multi = "f(x) ←
  r ← x → sort
  p ← x → positive → sort
  ⟨a: r → take(3) b: r → take(7) c: p → take(2) d: p → take(4)⟩";
    c.call("tessera/open", json!({"text":multi}));
    let r = c.call("tessera/optimize", json!({"revision":3}));
    assert_eq!(r["generated"], 3);
    assert_eq!(r["proofAttempts"], 1);
    assert_eq!(r["revision"], 4);
    assert_eq!(r["after"]["boundedEntries"], 11);
    assert_eq!(r["after"]["fullRankings"], 0);
    assert_eq!(r["trials"][0]["projections"].as_array().unwrap().len(), 2);
    c.finish();
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn optimizer_trial() {
    let mut c = Client::start("serve", true);
    c.call("tessera/open", json!({"text":RANK,"certify":"graph"}));
    let xs = (0..10000).map(|i| i * 7919 % 10007).collect::<Vec<_>>();
    let r = c.call(
        "tessera/optimize",
        json!({"revision":1,"objective":"runtime","input":xs}),
    );
    println!("runtime trial {r}");
    assert_eq!(r["generated"], 1);
    if r["status"] == "improved" {
        assert_eq!(r["equivalence"]["status"], "equivalent");
        assert!(
            r["after"]["medianNs"].as_u64().unwrap() * 100
                < r["before"]["medianNs"].as_u64().unwrap() * 95
        );
    } else {
        assert_eq!(r["reason"], "noImprovement");
    }
    let mut times = vec![];
    for k in 6..=16 {
        for small in 1..=3 {
            let spec = SPEC
                .replace('3', &small.to_string())
                .replace('7', &k.to_string());
            let base = c.call(
                "tessera/synthesize",
                json!({"spec":spec,"strategy":"local"}),
            );
            let start = Instant::now();
            let r = c.call("tessera/optimize", json!({"revision":base["revision"]}));
            times.push(start.elapsed());
            assert_eq!(r["status"], "improved", "{r}");
            assert_eq!(r["after"]["boundedEntries"], k);
            assert_eq!(r["certificateScope"], "selection");
        }
    }
    times.sort();
    println!(
        "33 warm workspace optimizations median {:?} p95 {:?}",
        times[16], times[31]
    );
    c.finish();
}
