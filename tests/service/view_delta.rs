use super::Client;
use serde_json::{Value, json};

const METHOD: &str = "tessera/viewDelta";
const SOURCE: &str = include_str!("../../examples/day1.tes");

fn reconstruct(mut full: Value, update: &Value) -> Value {
    if let Some(replacement) = update.get("full") {
        return replacement.clone();
    }
    for op in update["patch"].as_array().unwrap() {
        assert_eq!(op["op"], "replace");
        *full.pointer_mut(op["path"].as_str().unwrap()).unwrap() = op["value"].clone();
    }
    full
}

#[test]
fn dictionary_reuse_and_replacements_match_cold_views() {
    let mut c = Client::start("serve", false);
    let opened = c.call("tessera/open", json!({"text":SOURCE}));
    let id = &opened["revision"];
    let cold = c.call(METHOD, json!({"revision":id}));
    let mut full = c.call("tessera/view", json!({"revision":id}));
    assert_eq!(cold["full"], full);
    let mut handle = cold["handle"].clone();
    for kind in ["graph", "glyph", "pipeline"] {
        let warm = c.call(METHOD, json!({"revision":id,"view":kind,"base":handle}));
        assert_eq!(warm["base"], handle);
        assert!(warm.to_string().len() < cold.to_string().len());
        for op in warm["patch"].as_array().unwrap() {
            assert!(!op["path"].as_str().unwrap().starts_with("/dictionary"));
        }
        if kind == "graph" {
            assert_eq!(warm["patch"], json!([]));
        }
        full = reconstruct(full, &warm);
        assert_eq!(
            full,
            c.call("tessera/view", json!({"revision":id,"view":kind}))
        );
        handle = warm["handle"].clone();
    }
    let edited = c.call(
        "tessera/edit",
        json!({"revision":id,"text":SOURCE.replace("take 3","take 2")}),
    );
    let next = &edited["revision"];
    let update = c.call(
        METHOD,
        json!({"revision":next,"view":"pipeline","base":handle}),
    );
    assert!(update["patch"].is_array());
    let revised = reconstruct(full.clone(), &update);
    assert_ne!(full["snapshot"], revised["snapshot"]);
    assert_eq!(
        revised,
        c.call("tessera/view", json!({"revision":next,"view":"pipeline"}))
    );
    assert_eq!(
        c.rpc(METHOD, json!({"revision":next,"base":handle}))["error"]["code"],
        -32003
    );
    c.finish();
}

#[test]
fn invalid_requests_and_oversized_updates_leave_previous_base_usable() {
    let mut c = Client::start("serve", false);
    let id = c.call("tessera/open", json!({"text":SOURCE}))["revision"].clone();
    let other = c.call("tessera/open", json!({"text":SOURCE}))["revision"].clone();
    let cold = c.call(METHOD, json!({"revision":id}));
    let base = &cold["handle"];
    for (params, reason) in [
        (json!({"revision":id,"budget":-1}), "budget"),
        (
            json!({"revision":id,"base":base,"view":"glyph","budget":5}),
            "raise budget",
        ),
        (json!({"revision":id,"kind":"glyph"}), "optional view"),
        (
            json!({"revision":id,"view":"plain"}),
            "graph, pipeline or glyph",
        ),
        (json!({"revision":id,"base":9}), "string base"),
        (json!({"uri":"untitled:a"}), "uri with version"),
    ] {
        let error = &c.rpc(METHOD, params)["error"];
        assert_eq!(error["code"], -32602, "{error}");
        assert!(
            error["message"].as_str().unwrap().contains(reason),
            "{error}"
        );
    }
    assert_eq!(
        c.rpc(METHOD, json!({"revision":other,"base":base}))["error"]["code"],
        -32003
    );
    let params = json!({"revision":id,"base":base});
    let hit = c.call(METHOD, params.clone());
    let size = hit.to_string().len();
    assert_eq!(
        c.call(METHOD, json!({"revision":id,"base":base,"budget":size})),
        hit
    );
    assert_eq!(
        c.rpc(METHOD, json!({"revision":id,"base":base,"budget":size-1}))["error"]["code"],
        -32602
    );
    c.call("tessera/close", json!({"revision":id}));
    assert!(c.rpc(METHOD, params)["error"].is_object());
    c.finish();
}

#[test]
fn document_delta_tracks_unsaved_spans_and_expires_on_close() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    let uri = "untitled:delta";
    let doc = json!({"uri":uri,"version":1,"text":SOURCE});
    c.notify("textDocument/didOpen", json!({"textDocument":doc}));
    c.read();
    let cold = c.call(METHOD, json!({"uri":uri,"version":1}));
    c.notify("textDocument/didChange",json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":format!("# π\n{SOURCE}")}]}));
    c.read();
    assert_eq!(
        c.rpc(METHOD, json!({"uri":uri,"version":1,"base":cold["handle"]}))["error"]["code"],
        -32801
    );
    let update = c.call(METHOD, json!({"uri":uri,"version":2,"base":cold["handle"]}));
    assert_eq!(
        reconstruct(cold["full"].clone(), &update),
        c.call("tessera/view", json!({"uri":uri,"version":2}))
    );
    c.notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}));
    c.read();
    c.notify("textDocument/didOpen", json!({"textDocument":doc}));
    c.read();
    assert_eq!(
        c.rpc(
            METHOD,
            json!({"uri":uri,"version":1,"base":update["handle"]})
        )["error"]["code"],
        -32003
    );
    c.finish();
}
