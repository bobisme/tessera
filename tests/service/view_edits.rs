use super::{Client, origin_text};
use serde_json::{Value, json};

fn operation(source: &str, view: &Value, authored: &str) -> Value {
    view["dictionary"]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["origin"].is_number() && origin_text(source, view, &op["origin"]) == authored)
        .expect(authored)["id"]
        .clone()
}

#[test]
fn reviewed_edit_preserves_alias_sharing_and_compares_distinct_first_failures() {
    let source = "## order\nrequires input nonempty\nf(xs) ←\n  picked ← xs → take 1 # first check\n  alias ← picked\n  ⟨first: alias ∥ second: alias → take 3⟩\n";
    let mut c = Client::start("serve", false);
    let base = c.call("tessera/open", json!({"text":source}));
    let view = c.call(
        "tessera/view",
        json!({"revision":base["revision"],"view":"pipeline"}),
    );
    let mut request = json!({"revision":base["revision"],"snapshot":view["snapshot"],
        "operation":operation(source,&view,"take 1"),"value":2,
        "inputs":[[7],[2,3,5,7]]});
    let review = c.call("tessera/prepareViewEdit", request.clone());
    assert_eq!(review["patch"]["before"], "1");
    assert_eq!(review["patch"]["after"], "2");
    assert_eq!(review["sharing"]["uses"], json!([1, 2, 1]));
    assert_eq!(review["sharing"]["preserved"], true);
    let failure = &review["comparison"]["firstFailureChange"];
    assert_eq!(failure["input"], json!([7]));
    assert_eq!(failure["before"]["failure"]["operation"], "take");
    assert_eq!(failure["after"]["failure"]["operation"], "take");
    assert_ne!(failure["before"]["work"], failure["after"]["work"]);
    assert!(review["comparison"]["resultChange"].is_null()); // no joint success
    assert_eq!(
        c.rpc("tessera/inspectGraph", json!({"revision":2}))["error"]["code"],
        -32001
    );

    let relocated = c.call(
        "tessera/edit",
        json!({"revision":1,"text":format!("# moved\n{source}")}),
    );
    request["revision"] = relocated["revision"].clone();
    assert!(
        c.rpc("tessera/prepareViewEdit", request)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stale view")
    );
    assert_eq!(
        c.rpc(
            "tessera/applyViewEdit",
            json!({"revision":2,"review":review["review"]})
        )["error"]["code"],
        -32003
    );
    let applied = c.call(
        "tessera/applyViewEdit",
        json!({"revision":1,"review":review["review"]}),
    );
    assert_eq!(applied["head"], 1);
    let current = c.call(
        "tessera/inspectGraph",
        json!({"revision":applied["revision"]}),
    );
    assert_eq!(current["text"], source.replace("take 1", "take 2"));
    assert_eq!(
        c.call("tessera/inspectGraph", json!({"revision":1}))["text"],
        source
    );
    assert_eq!(
        c.rpc(
            "tessera/applyViewEdit",
            json!({"revision":1,"review":review["review"]})
        )["error"]["code"],
        -32003
    );
    c.finish();
}

#[test]
fn review_preserves_ordered_results_and_rejects_ambiguous_expansions() {
    let source = concat!(
        "solve(xs) ←\n  counts ← frequencies(xs) # same table\n",
        "  ⟨most: counts → keysByCount(desc) → take(3) → product ∥ least: counts → keysByCount(asc) → take(3) → product⟩\n"
    );
    let mut c = Client::start("serve", false);
    c.call("tessera/open", json!({"text":source}));
    let view = c.call("tessera/view", json!({"revision":1,"view":"pipeline"}));
    let review = c.call(
        "tessera/prepareViewEdit",
        json!({"revision":1,"snapshot":view["snapshot"],
        "operation":operation(source,&view,"keysByCount(desc)"),"value":"asc","inputs":[[5,5,2,3,3,3,1,7]]}),
    );
    assert_eq!(review["sharing"]["uses"][1], 2);
    assert_eq!(
        review["comparison"]["resultChange"]["before"],
        json!([["most", 30], ["least", 14]])
    );
    assert_eq!(
        review["comparison"]["resultChange"]["after"],
        json!([["most", 14], ["least", 14]])
    );
    let applied = c.call(
        "tessera/applyViewEdit",
        json!({"revision":1,"review":review["review"]}),
    );
    assert_eq!(
        c.call(
            "tessera/inspectGraph",
            json!({"revision":applied["revision"]})
        )["text"],
        source.replace("desc", "asc")
    );

    let source = "prefix(xs) ← xs → take(3)\nmain(xs) ← ⟨a: prefix(xs) ∥ b: prefix(reverse(xs))⟩\n";
    let base = c.call("tessera/open", json!({"text":source}));
    let view = c.call("tessera/view", json!({"revision":base["revision"]}));
    let reply = c.rpc(
        "tessera/prepareViewEdit",
        json!({"revision":base["revision"],"snapshot":view["snapshot"],
        "operation":operation(source,&view,"take(3)"),"value":4}),
    );
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ambiguous origin"),
        "{reply}"
    );
    c.finish();
}

#[test]
fn buffer_review_round_trips_through_aliases_with_a_shared_hole() {
    let source = include_str!("../fixtures/authoring-shared-hole.tes");
    let uri = "untitled:shared-hole";
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let view = c.call("tessera/view", json!({"uri":uri,"version":1}));
    let request = |version, view: &Value, direction: &str| {
        json!({"uri":uri,"version":version,
        "snapshot":view["snapshot"],"operation":operation(source,view,"keysByCount(asc)"),
        "value":direction,"inputs":[[2,3,5,7]]})
    };
    let prepare = request(1, &view, "desc");
    let review = c.call("tessera/prepareViewEdit", prepare.clone());
    assert_eq!(review["sharing"]["preserved"], true);
    let evidence = &review["comparison"]["samples"][0];
    for side in ["before", "after"] {
        let run = &evidence[side];
        assert_eq!(run["status"], "determined", "{run}");
        assert_eq!(run["successful_paths"], 24);
        assert_eq!(run["min"]["value"], 0);
        assert_eq!(run["max"]["value"], 0);
        assert_eq!(run["max"]["choices"].as_array().unwrap().len(), 1);
    }
    let change = |c: &mut Client, version, text: &str| {
        c.notify(
            "textDocument/didChange",
            json!({"textDocument":{"uri":uri,"version":version},
            "contentChanges":[{"text":text}]}),
        );
        c.read();
    };
    let apply =
        |version, review: &Value| json!({"uri":uri,"version":version,"review":review["review"]});
    change(&mut c, 2, source); // same bytes but a different editor version
    assert_eq!(
        c.rpc("tessera/applyViewEdit", apply(1, &review))["error"]["code"],
        -32801
    );
    assert_eq!(
        c.rpc("tessera/applyViewEdit", apply(2, &review))["error"]["code"],
        -32003
    );

    let mut prepare = prepare;
    prepare["version"] = json!(2);
    let review = c.call("tessera/prepareViewEdit", prepare);
    let reply = c.call("tessera/applyViewEdit", apply(2, &review));
    let patch = &reply["edit"]["documentChanges"][0];
    assert_eq!(patch["textDocument"], json!({"uri":uri,"version":2}));
    let edit = &patch["edits"][0];
    assert_eq!(edit["newText"], "desc");
    let start = &edit["range"]["start"];
    let line = source
        .lines()
        .nth(start["line"].as_u64().unwrap() as usize)
        .unwrap();
    assert_eq!(
        start["character"],
        line.split_once("asc").unwrap().0.encode_utf16().count()
    );
    assert_eq!(
        c.call("tessera/view", json!({"uri":uri,"version":2}))["snapshot"],
        view["snapshot"]
    );
    let edited = source.replace("keysByCount(asc)", "keysByCount(desc)");
    change(&mut c, 3, &edited);
    let current = c.call("tessera/view", json!({"uri":uri,"version":3}));
    assert_eq!(view["holes"], current["holes"]);
    let inverse = current["dictionary"]["operations"]
        .as_array()
        .unwrap()
        .iter()
        .rfind(|op| {
            op["origin"].is_number()
                && origin_text(&edited, &current, &op["origin"]) == "keysByCount(desc)"
        })
        .unwrap()["id"]
        .clone();
    let review = c.call(
        "tessera/prepareViewEdit",
        json!({"uri":uri,"version":3,
        "snapshot":current["snapshot"],"operation":inverse,"value":"asc","inputs":[[2,3,5,7]]}),
    );
    c.call("tessera/applyViewEdit", apply(3, &review));
    change(&mut c, 4, source);
    assert_eq!(
        c.call("tessera/view", json!({"uri":uri,"version":4}))["snapshot"],
        view["snapshot"]
    );
    c.finish();
}
