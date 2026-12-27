use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
    time::Instant,
};

struct Client {
    child: Child,
    stdout: BufReader<ChildStdout>,
    _cache: tempfile::TempDir,
}

impl Client {
    fn start(mode: &str, lean: bool) -> Self {
        Self::start_with(&[mode], lean)
    }

    fn start_with(args: &[&str], lean: bool) -> Self {
        let cache = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .env("TESSERA_CACHE_DIR", cache.path().join("proofs"))
            .env("TESSERA_WORKER", "local");
        if !lean {
            cmd.env("TESSERA_LEAN", "/missing");
        }
        let mut child = cmd.spawn().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            stdout,
            _cache: cache,
        }
    }
    fn write(&mut self, s: &str) {
        let input = self.child.stdin.as_mut().unwrap();
        write!(input,"Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{s}",s.len()).unwrap();
        input.flush().unwrap();
    }
    fn read(&mut self) -> Value {
        let mut header = String::new();
        self.stdout.read_line(&mut header).unwrap();
        let n = header
            .strip_prefix("Content-Length: ")
            .unwrap()
            .trim()
            .parse::<usize>()
            .unwrap();
        header.clear();
        self.stdout.read_line(&mut header).unwrap();
        assert_eq!(header, "\r\n");
        let mut buffer = vec![0; n];
        self.stdout.read_exact(&mut buffer).unwrap();
        serde_json::from_slice(&buffer).unwrap()
    }
    fn notify(&mut self, m: &str, p: Value) {
        self.write(&json!({"jsonrpc":"2.0","method":m,"params":p}).to_string());
    }
    fn rpc(&mut self, m: &str, p: Value) -> Value {
        self.write(&json!({"jsonrpc":"2.0","id":"abc","method":m,"params":p}).to_string());
        let reply = self.read();
        assert_eq!(reply["id"], "abc", "{reply}");
        reply
    }
    fn call(&mut self, m: &str, p: Value) -> Value {
        let mut reply = self.rpc(m, p);
        assert!(reply.get("result").is_some(), "{reply}");
        reply["result"].take()
    }
    fn finish(&mut self) {
        self.call("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        self.child.stdin.take();
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn agent_trace_query_requires_host_opt_in_and_accepts_no_paths() {
    use tessera::observe::{
        CapturePolicy, Classification, Grant, Mode,
        events::{MetadataRecorder, write_trace},
        query::Snapshot,
    };
    let policy = CapturePolicy::new(
        Grant::Metadata,
        Grant::Metadata,
        Grant::Metadata,
        Grant::Metadata,
    );
    let graph = tessera::parse("f(xs) ← xs → take 2").unwrap();
    let recorder =
        MetadataRecorder::new(&graph, Mode::Optimized, policy, Classification::Public, 5).unwrap();
    let (_, recording) = recorder.run_with(vec![1], |_| ());
    let mut bytes = vec![];
    write_trace(&mut bytes, &recording).unwrap();
    let snapshot = String::from_utf8(bytes).unwrap();
    let params = json!({"snapshot": snapshot});
    let mut denied = Client::start("serve", false);
    assert_eq!(
        denied.rpc("tessera/queryTrace", params.clone())["error"]["message"],
        "observation withheld by policy"
    );
    denied.finish();

    let mut permitted = Client::start_with(&["serve", "--observe"], false);
    assert_eq!(
        permitted.rpc("tessera/queryTrace", json!({"path": "/usr/share/private"}))["error"]["code"],
        -32602
    );
    let expected =
        Snapshot::read(snapshot.as_bytes(), false, policy, Classification::Public).unwrap();
    assert_eq!(
        permitted.call("tessera/queryTrace", params),
        json!(expected.view())
    );
    permitted.finish();
}

impl Drop for Client {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

#[test]
fn preview_rechecks_dependencies_and_rejects_stale_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.tes");
    let helper = dir.path().join("helper.tes");
    let source = "use api (rank)\nmain(x) ← ⟨picked: rank x → take 2 ∥ total: sum x⟩";
    std::fs::write(&app, source).unwrap();
    std::fs::write(dir.path().join("api.tes"), "pub use helper (rank)").unwrap();
    std::fs::write(&helper, "pub rank(x) ← x → sort").unwrap();
    let uri = format!("file://{}", app.display());
    let helper_uri = format!("file://{}", helper.display());
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let request = json!({"uri":uri,"version":1,"input":[3,1,2]});
    let first = c.call("tessera/preview", request.clone());
    assert_eq!(
        first["outcome"]["fields"],
        json!([["picked", [1, 2]], ["total", 6]])
    );
    assert_eq!(
        c.call("tessera/preview", request.clone())["reuse"]["reusedNodes"],
        3
    );
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":helper_uri,"version":1,"text":"pub rank(x) ← x → reverse"}}),
    );
    c.read();
    let mut stale = request.clone();
    stale["snapshot"] = first["snapshot"].clone();
    assert_eq!(c.rpc("tessera/preview", stale)["error"]["code"], -32801);
    let changed = c.call("tessera/preview", request.clone());
    assert_eq!(
        changed["outcome"]["fields"],
        json!([["picked", [2, 1]], ["total", 6]])
    );
    assert_eq!(changed["reuse"]["reusedNodes"], 1);
    assert_eq!(changed["reuse"]["invalidatedNodes"], 2);
    assert_ne!(changed["snapshot"], first["snapshot"]);
    let mut full_request = request.clone();
    full_request["mode"] = json!("full");
    let full = c.call("tessera/preview", full_request);
    assert_eq!(full["outcome"], changed["outcome"]);
    c.notify(
        "textDocument/didClose",
        json!({"textDocument":{"uri":helper_uri}}),
    );
    c.read();
    assert_eq!(
        c.call("tessera/preview", request.clone())["snapshot"],
        first["snapshot"]
    );
    std::fs::remove_file(&helper).unwrap();
    assert!(
        c.rpc("tessera/preview", request.clone())["error"]["message"]
            .as_str()
            .unwrap()
            .contains("helper")
    );
    // Restore on disk with no watcher notification.
    std::fs::write(&helper, "pub rank(x) ← x → reverse").unwrap();
    assert_eq!(
        c.call("tessera/preview", request)["reuse"]["reusedNodes"],
        0
    );
    c.finish();
}

#[test]
fn preview_uses_current_contracts_diagnostics_and_failure_order() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    let uri = "untitled:preview";
    let source = "f(x) ← ⟨prefix: x → take 3 ∥ total: sum x⟩";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let change = |c: &mut Client, version, source: &str| {
        c.notify(
            "textDocument/didChange",
            json!({
                "textDocument":{"uri":uri,"version":version},
                "contentChanges":[{"text":source}]
            }),
        );
        c.read();
    };
    let compare = |c: &mut Client, version, input| {
        let run = |c: &mut Client, mode| {
            c.call(
                "tessera/preview",
                json!({"uri":uri,"version":version,"input":input,"mode":mode}),
            )
        };
        let incremental = run(c, "incremental");
        assert_eq!(incremental["outcome"], run(c, "full")["outcome"]);
        incremental
    };
    let good = json!([2, 3, 4]);
    compare(&mut c, 1, good.clone());
    let postcondition = format!("ensures prefix nonincreasing\n{source}");
    change(&mut c, 2, &postcondition);
    let failed = compare(&mut c, 2, good.clone());
    assert_eq!(failed["reuse"]["reusedNodes"], 2);
    assert_eq!(failed["reuse"]["retainedBytes"], 0);
    assert_eq!(failed["outcome"]["failure"]["class"], "postcondition");
    let competing = json!([]);
    assert_eq!(
        compare(&mut c, 2, competing.clone())["outcome"]["failure"]["operation"],
        "take"
    );
    change(
        &mut c,
        3,
        "f(x) ← ⟨middle: x → selectRank(1/2, lower) ∥ prefix: x → take 3⟩",
    );
    assert_eq!(
        compare(&mut c, 3, competing)["outcome"]["failure"]["operation"],
        "select_rank"
    );
    change(&mut c, 4, "f(x) ←");
    assert_eq!(
        c.rpc(
            "tessera/preview",
            json!({"uri":uri,"version":3,"input":good})
        )["error"]["code"],
        -32801
    );
    assert!(
        c.rpc(
            "tessera/preview",
            json!({"uri":uri,"version":4,"input":good})
        )
        .get("result")
        .is_none()
    );
    c.finish();
}

#[test]
fn shared_operations_keep_revision_local_spans() {
    let mut c = Client::start("serve", false);
    let original = "f(xs) ← xs → take 3";
    let edited = "f(xs) ← xs →    take 3";
    c.call("tessera/open", json!({"text":original}));
    let next = c.call("tessera/edit", json!({"revision":1,"text":edited}));
    assert_eq!(next["sharedNodes"], 1);
    for (revision, text) in [(2, edited), (1, original)] {
        let reply = c.rpc("tessera/run", json!({"revision":revision,"input":[]}));
        assert_eq!(
            reply["error"]["data"]["declaration"]["start"],
            text.find("take").unwrap()
        );
    }
    c.finish();
}

fn origin_text<'a>(source: &'a str, view: &Value, id: &Value) -> &'a str {
    let site = &view["dictionary"]["sources"]["sites"][id.as_u64().unwrap() as usize];
    let bytes = &site["location"]["bytes"];
    &source[bytes["start"].as_u64().unwrap() as usize..bytes["end"].as_u64().unwrap() as usize]
}

#[path = "service/view_delta.rs"]
mod view_delta;
#[path = "service/view_edits.rs"]
mod view_edits;

#[test]
fn authoring_views_share_slots_and_trace_take_to_distinct_input_keys() {
    let mut c = Client::start("serve", false);
    let named = include_str!("../examples/day1.tes");
    let glyph = include_str!("../examples/day1-glyph.tes");
    for (source, take_text, frequencies_text) in
        [(named, "take 3", "frequencies xs"), (glyph, "↑3", "⊕⧻")]
    {
        let opened = c.call("tessera/open", json!({"text":source}));
        let id = &opened["revision"];
        let view =
            |c: &mut Client, kind: &str| c.call("tessera/view", json!({"revision":id,"view":kind}));
        let graph = view(&mut c, "graph");
        let pipeline = view(&mut c, "pipeline");
        let compact = view(&mut c, "glyph");
        assert_eq!(pipeline["dictionary"], graph["dictionary"]);
        assert_eq!(compact["dictionary"], graph["dictionary"]);
        assert_eq!(graph["dictionary"]["slots"][1]["ty"], "ordered_counts");
        assert_eq!(graph["uses"][1], 2);
        if source == named {
            assert_eq!(graph["bindings"][1], json!(["counts"]));
        }
        assert_eq!(graph["outputs"], json!([["most", 4], ["least", 7]]));
        assert!(
            graph["rows"][2]["text"]
                .as_str()
                .unwrap()
                .ends_with("keysByCount(desc, %1)")
        );
        assert!(
            pipeline["rows"][2]["text"]
                .as_str()
                .unwrap()
                .ends_with("%1 → keysByCount(desc)")
        );
        assert!(
            compact["rows"][2]["text"]
                .as_str()
                .unwrap()
                .ends_with("⍖ %1")
        );
        assert!(
            compact["rows"][5]["text"]
                .as_str()
                .unwrap()
                .ends_with("⍏ %1")
        );
        let operations = &graph["dictionary"]["operations"];
        assert_eq!(
            origin_text(source, &graph, &operations[0]["origin"]),
            frequencies_text
        );
        for (index, (take, path, status)) in [
            (3, json!([2, 1, 0]), "runtime_check"),
            (6, json!([5, 1, 0]), "established_on_reach"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                graph["take_requirements"][index]["distinct_input_path"],
                path
            );
            assert_eq!(graph["take_requirements"][index]["check"]["minimum"], 3);
            assert_eq!(graph["take_requirements"][index]["check"]["status"], status);
            assert_eq!(
                origin_text(source, &graph, &operations[take - 1]["origin"]),
                take_text
            );
        }
        let after = c.call("tessera/inspectGraph", json!({"revision":id}));
        assert_eq!(after["text"], source);
        assert_eq!(after["head"], *id);
        assert_eq!(after["graphCertified"], false);
    }
    c.finish();
}

#[test]
fn authoring_view_does_not_treat_filtered_keys_as_all_input_keys() {
    let mut c = Client::start("serve", false);
    let source = "f(xs) ← xs → positive → frequencies → keysByCount(desc) → take 3";
    let opened = c.call("tessera/open", json!({"text":source}));
    let result = c.call("tessera/view", json!({"revision":opened["revision"]}));
    let requirement = &result["take_requirements"][0];
    assert_eq!(requirement["check"]["status"], "runtime_check");
    assert!(requirement["distinct_input_path"].is_null());
    c.finish();
}

#[test]
fn editor_views_follow_unsaved_source_and_check_promises_statically() {
    let mut c = Client::start("lsp", false);
    let uri = "untitled:view";
    let source = "# Card count\r\nrequires input distinct-count ≥ 3\r\nensures result sum-of input\r\n𝑓(xs) ← xs → frequencies → keysByCount(desc) → take 3 → product\r\n";
    c.call("initialize", json!({"capabilities":{}}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    let diag = c.read();
    assert!(
        diag["params"]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("unconfirmed")
    );
    let edited = source.replace("→ take 3", "→    take 3");
    c.notify(
        "textDocument/didChange",
        json!({
            "textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":edited}]
        }),
    );
    c.read();
    let result = c.call(
        "tessera/view",
        json!({"uri":uri,"version":2,"view":"glyph"}),
    );
    assert_eq!(result["document"], json!({"uri":uri,"version":2}));
    let take = &result["dictionary"]["operations"][2];
    assert_eq!(origin_text(&edited, &result, &take["origin"]), "take 3");
    assert_eq!(
        result["take_requirements"][0]["check"]["status"],
        "established_on_reach"
    );
    let clause = &result["dictionary"]["contracts"][0];
    assert_eq!(
        origin_text(&edited, &result, &clause["origin"]),
        "requires input distinct-count ≥ 3"
    );
    assert_eq!(result["analysis"]["unresolved"], 1);
    assert!(
        result["analysis"]["contracts"][1]
            .as_str()
            .unwrap()
            .starts_with("unconfirmed:")
    );
    assert_eq!(
        c.rpc("tessera/view", json!({"uri":uri,"version":1}))["error"]["code"],
        -32801
    );
    c.notify(
        "textDocument/didChange",
        json!({
            "textDocument":{"uri":uri,"version":3},"contentChanges":[{"text":"f(xs) ← xs →"}]
        }),
    );
    c.read();
    assert_eq!(
        c.rpc("tessera/view", json!({"uri":uri,"version":3}))["error"]["code"],
        -32001
    );
    c.finish();
}

#[test]
fn execution_failures_expose_class_counts_and_span_without_parsing_messages() {
    let mut client = Client::start("serve", false);
    let text = "requires input nonempty\nensures result sum-of input\nf(xs) ← length(xs)\n";
    let id = client.call("tessera/open", json!({"text":text}))["revision"].clone();
    for (input, class, operation, line) in [
        (json!([]), "precondition", "requires", 1),
        (json!([2]), "postcondition", "ensures", 2),
        (json!([i64::MAX, 1]), "postcondition", "ensures", 2),
    ] {
        let reply = client.rpc("tessera/run", json!({"revision":id,"input":input}));
        let failure = &reply["error"]["data"];
        assert_eq!(reply["error"]["code"], -32000, "{reply}");
        assert_eq!(failure["class"], class);
        assert_eq!(failure["operation"], operation);
        assert_eq!(failure["declaration"]["line"], line);
        if class == "precondition" {
            assert_eq!(
                failure["counts"],
                json!({"unit":"elements","observed":0,"permitted":1})
            );
        }
    }
    let reply = client.rpc(
        "tessera/run",
        json!({"revision":id,"input":[1],"target":"cuda"}),
    );
    assert_eq!(reply["error"]["data"]["class"], "unsupported_target");
    assert_eq!(reply["error"]["data"]["operation"], "run");
    assert_eq!(reply["error"]["data"]["target"], "cuda");
    assert_eq!(
        client.call(
            "tessera/run",
            json!({"revision":id,"input":[1],"target":"cpu"})
        )["fields"],
        json!([["result", 1]])
    );
    let counterexample = client.call("tessera/findCounterexample", json!({"revision":id}));
    assert_eq!(counterexample["found"], true);
    assert_eq!(counterexample["failure"]["class"], "postcondition");
    client.finish();
}

#[test]
fn native_cpu_cli_and_service_report_the_same_failure_sites() {
    let mut client = Client::start("serve", false);
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    let input_file = dir.path().join("input");
    let max = i64::MAX;
    let cases = [
        (
            "f(xs) ← xs → frequencies → keysByCount(desc) → take 3 → sum\n",
            json!([7, 7, 9]),
            "",
            "bounds",
            "take",
            1,
            json!({"unit":"elements","observed":2,"permitted":3}),
        ),
        (
            "checked(x) ← x → take 5\nf(xs) ← ⟨first: checked xs ∥ later: xs → take 9⟩\n",
            json!([max, 1]),
            "",
            "bounds",
            "take",
            1,
            json!({"unit":"elements","observed":2,"permitted":5}),
        ),
        (
            "f(a,b) : Matrix I64 m k × Matrix I64 k n → Matrix I64 m n ← a @ b\n",
            json!([max, 2]),
            "m=1,k=1,n=1",
            "arithmetic",
            "matmul",
            1,
            Value::Null,
        ),
        (
            "f(a,b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b\n",
            json!([1]),
            "m=1,k=1,n=1",
            "precondition",
            "input_shape",
            1,
            json!({"unit":"elements","observed":1,"permitted":2}),
        ),
        (
            "f(a) : Matrix I64 n 2 → Vec I64 n ← a → sumAxis 1\n",
            json!([max, 1]),
            "n=1",
            "arithmetic",
            "sumAxis",
            1,
            Value::Null,
        ),
        (
            "f(a) : Matrix F64 n 1 → F64 ← sum (a → softmax 0)\n",
            json!([]),
            "n=0",
            "bounds",
            "softmax",
            1,
            Value::Null,
        ),
        (
            "f(x) : Vec F64 n → Vec F64 n ←\n  loss ← x → abs → sum\n  grad(loss,x)\n",
            json!([0]),
            "n=1",
            "arithmetic",
            "abs",
            2,
            Value::Null,
        ),
        (
            "f(a,b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b\n",
            json!([]),
            "m=5000,k=0,n=5000",
            "resource_limit",
            "matmul",
            1,
            json!({"unit":"elements","observed":25_000_000,"permitted":16_777_216}),
        ),
    ];
    for (i, (source, input, dims, class, operation, line, counts)) in cases.into_iter().enumerate()
    {
        std::fs::write(&entry, source).unwrap();
        let data = input
            .as_array()
            .unwrap()
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        std::fs::write(&input_file, &data).unwrap();
        let exe = dir.path().join(format!("native-{i}"));
        let mut cli = Command::new(env!("CARGO_BIN_EXE_tessera"));
        let build = cli
            .args(["build", "--backend", "rust"])
            .arg(&entry)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{source}: {}",
            String::from_utf8_lossy(&build.stderr)
        );

        let dims_arg = if dims.is_empty() {
            &[][..]
        } else {
            &["--dims", dims][..]
        };
        let cli = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["run", "--json"])
            .arg(&entry)
            .arg(&input_file)
            .args(dims_arg)
            .output()
            .unwrap();
        let native = Command::new(&exe)
            .arg("--json")
            .args(dims_arg)
            .stdin(std::fs::File::open(&input_file).unwrap())
            .output()
            .unwrap();
        let decode = |out: std::process::Output| {
            assert!(!out.status.success(), "{source}: {:?}", out);
            assert!(out.stdout.is_empty(), "{source}: {:?}", out);
            serde_json::from_slice::<Value>(&out.stderr).unwrap_or_else(|e| {
                panic!("{source}: {e}: {}", String::from_utf8_lossy(&out.stderr))
            })
        };
        let cli = decode(cli);
        let native = decode(native);
        let revision = client.call("tessera/open", json!({"text":source}))["revision"].clone();
        let reply = client.rpc(
            "tessera/run",
            json!({"revision":revision,"input":input,"dims":dims}),
        );
        assert_eq!(reply["error"]["code"], -32000, "{reply}");
        let rpc = &reply["error"]["data"];
        for failure in [&cli, &native, rpc] {
            assert_eq!(failure["class"], class, "{source}: {failure}");
            assert_eq!(failure["operation"], operation, "{source}: {failure}");
            assert_eq!(failure["counts"], counts, "{source}: {failure}");
            assert_eq!(failure["declaration"]["line"], line, "{source}: {failure}");
        }
        for key in ["declaration", "call"] {
            assert_eq!(cli[key], native[key], "{source}");
            let mut span = native[key].clone();
            if let Some(fields) = span.as_object_mut() {
                fields.remove("file");
            }
            assert_eq!(span, rpc[key], "{source}");
        }
        client.call("tessera/close", json!({"revision":revision}));
    }
    client.finish();
}

#[test]
fn tensor_service_runs_and_edits_without_list_proof_claims() {
    let mut client = Client::start("serve", false);
    let source = include_str!("../examples/matmul.tes");
    let opened = client.call("tessera/open", json!({"text":source}));
    assert_eq!(opened["executionModel"], "tensor");
    assert_eq!(opened["graphCertified"], false);
    let revision = opened["revision"].clone();
    let result = client.call(
        "tessera/run",
        json!({"revision":revision,"input":[2,3,4,5],"dims":"m=1,k=2,n=1","inspect":true}),
    );
    assert_eq!(result["fields"], json!([["result", [[23]]]]));
    assert_eq!(result["trace"].as_array().unwrap().len(), 3);
    assert_eq!(result["trace"][2]["expression"], "matmul");
    assert_eq!(
        client.rpc(
            "tessera/certify",
            json!({"revision":revision,"scope":"graph"})
        )["error"]["code"],
        -32602,
    );
    let edited = client.call("tessera/edit", json!({"revision":revision,"text":source}));
    assert_eq!(edited["parent"], revision);
    client.call("tessera/release", json!({"revision":edited["revision"]}));
    client.finish();
}

#[test]
fn revision_quota_returns_structured_counts_and_allows_retry() {
    let mut client = Client::start("serve", false);
    let source = json!({"text":"f(xs) ← xs"});
    let first = client.call("tessera/open", source.clone())["revision"].clone();
    for _ in 1..1024 {
        client.call("tessera/open", source.clone());
    }
    let reply = client.rpc("tessera/open", source.clone());
    let failure = &reply["error"]["data"];
    assert_eq!(reply["error"]["code"], -32004);
    assert_eq!(failure["class"], "resource_limit");
    assert_eq!(failure["operation"], "open_revision");
    assert_eq!(
        failure["counts"],
        json!({"unit":"revisions","observed":1025,"permitted":1024})
    );
    client.call("tessera/close", json!({"revision":first}));
    assert_eq!(client.call("tessera/open", source)["revision"], 1025);
    client.finish();
}

#[test]
fn determination_works_in_session_and_on_current_editor_selection() {
    let source = include_str!("../examples/specs/frequency-ties.tes");
    let input = json!([5, 5, 2, 2, 3, 3, 1, 7]);
    let mut session = Client::start("serve", false);
    let report = session.call(
        "tessera/determine",
        json!({"spec":source,"selection":"product result.popular","input":input}),
    );
    assert_eq!(report["determination"]["scope"], "concrete_input");
    assert_eq!(report["determination"]["witness"]["value"], 30);
    session.finish();

    let mut editor = Client::start("lsp", false);
    let capabilities = editor.call("initialize", json!({}));
    assert_eq!(
        capabilities["capabilities"]["experimental"]["tesseraDetermine"],
        true
    );
    let uri = "untitled:frequencies";
    editor.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    assert_eq!(editor.read()["method"], "textDocument/publishDiagnostics");
    let params = json!({
        "textDocument":{"uri":uri,"version":1},
        "input":input,
        "range":{"start":{"line":7,"character":12},"end":{"line":7,"character":23}}
    });
    let report = editor.call("tessera/determine", params.clone());
    assert_eq!(report["selected_expression"], "result.rare");
    assert_eq!(
        report["determination"]["witness"]["first_value"],
        json!([1, 7, 5])
    );
    assert_eq!(
        report["determination"]["witness"]["second_value"],
        json!([1, 7, 2])
    );

    let updated = source.replace(
        "  ← ?",
        "    ensures result.rare ties-by-first-occurrence\n  ← ?",
    );
    editor.notify(
        "textDocument/didChange",
        json!({
            "textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":updated}]
        }),
    );
    assert_eq!(editor.read()["method"], "textDocument/publishDiagnostics");
    assert_eq!(
        editor.rpc("tessera/determine", params.clone())["error"]["code"],
        -32801
    );
    let mut current = params;
    current["textDocument"]["version"] = json!(2);
    current["selection"] = json!("product result.rare");
    let report = editor.call("tessera/determine", current);
    assert_eq!(report["determination"]["status"], "proved");
    assert_eq!(report["determination"]["witness"]["value"], 35);
    editor.finish();
}

#[test]
fn rpc_recovery_and_forks() {
    let mut c = Client::start("serve", false);
    c.write("{");
    assert_eq!(c.read()["error"]["code"], -32700);
    c.write(
        r#"[{"jsonrpc":"2.0","method":"unknown"},{"jsonrpc":"2.0","method":"unknown","id":0},{}]"#,
    );
    let batch = c.read();
    assert_eq!(batch[0]["error"]["code"], -32601);
    assert_eq!(batch[1]["error"]["code"], -32600);
    let first = c.call("tessera/open", json!({"text":"f(x) ← x → sort → take 2"}));
    assert_eq!(first["revision"], 1);
    assert!(
        c.rpc("tessera/edit", json!({"revision":1,"text":"invalid"}))
            .get("error")
            .is_some()
    );
    assert_eq!(
        c.rpc(
            "tessera/edit",
            json!({"revision":1,"text":"f(x) ← x","certify":"graph"})
        )["error"]["code"],
        -32010
    );
    let next = c.call(
        "tessera/edit",
        json!({"revision":1,"text":"f(x) ← x → sort → take 3"}),
    );
    assert_eq!(next["revision"], 2);
    assert_eq!(next["head"], 1);
    assert_eq!(next["sharedNodes"], 1);
    let result = c.call("tessera/run", json!({"revision":1,"input":[4,1,2]}));
    assert_eq!(result["fields"][0][1], json!([1, 2]));
    let result = c.call(
        "tessera/run",
        json!({"revision":2,"input":[4,1,2],"inspect":true}),
    );
    assert_eq!(result["fields"][0][1], json!([1, 2, 4]));
    assert_eq!(result["trace"].as_array().unwrap().len(), 3);
    let change = c.call(
        "tessera/explainInvalidation",
        json!({"revision":2,"against":1}),
    );
    assert_eq!(change["removed"].as_array().unwrap().len(), 1);
    assert_eq!(change["added"].as_array().unwrap().len(), 1);
    assert_eq!(
        c.call("tessera/findCounterexample", json!({"revision":1}))["found"],
        true
    );
    assert_eq!(
        c.call("tessera/comparePlans", json!({"revision":2,"against":1}))["status"],
        "different"
    );
    assert!(
        c.rpc("tessera/promote", json!({"revision":2,"expectedHead":1}))
            .get("error")
            .is_some()
    );
    c.call("tessera/release", json!({"revision":2}));
    assert_eq!(
        c.rpc("tessera/inspectGraph", json!({"revision":2}))["error"]["code"],
        -32001
    );
    c.call("tessera/close", json!({"revision":1}));
    assert!(
        c.rpc("tessera/inspectGraph", json!({"revision":1}))
            .get("error")
            .is_some()
    );
    c.finish();
}

#[test]
fn primitive_catalogue_is_shared_by_agent_hover_and_plan() {
    let mut agent = Client::start("serve", false);
    let info = agent.call("tessera/primitives", json!({"name":"↑"}));
    let text = "f(xs) ← xs → take 2";
    let opened = agent.call("tessera/open", json!({"text":text}));
    let plan = agent.call(
        "tessera/inspectGraph",
        json!({"revision":opened["revision"]}),
    );
    assert_eq!(
        plan["primitivePlan"]["slots"][0]["primitive"],
        info["primitives"][0]
    );
    assert_eq!(info["primitives"][0]["failures"], json!(["bounds"]));
    assert_eq!(
        agent.rpc("tessera/primitives", json!({"name":"missing"}))["error"]["code"],
        -32602
    );
    agent.finish();

    let mut editor = Client::start("lsp", false);
    editor.call("initialize", json!({"capabilities":{}}));
    editor.notify("initialized", json!({}));
    for (uri, source, needle, builtin) in [
        ("untitled:primitive", text, "take", true),
        ("untitled:glyph", "f ← ↑2", "↑", true),
        ("untitled:shadow", "f(take) ← take → sort", "take", false),
    ] {
        editor.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
        );
        editor.read();
        let character = source[..source.rfind(needle).unwrap()]
            .encode_utf16()
            .count();
        let hover = editor.call(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri},"position":{"line":0,"character":character}}),
        );
        let docs = tessera::catalogue::find("take").next().unwrap().describe();
        assert_eq!(
            hover["contents"]["value"]
                .as_str()
                .unwrap_or("")
                .contains(&docs),
            builtin,
            "{hover}"
        );
    }
    editor.finish();
}

#[test]
fn hover_shows_the_type_of_a_constant() {
    let mut editor = Client::start("lsp", false);
    editor.call("initialize", json!({"capabilities":{}}));
    editor.notify("initialized", json!({}));
    let dir = tempfile::tempdir().unwrap();
    let uri = format!("file://{}", dir.path().join("p.tes").display());
    let source =
        "limit : Int ← 100\nname ← \"x\"\nmain(n: Int) → (Int, String) ← (n + limit, name)\n";
    std::fs::write(dir.path().join("p.tes"), source).unwrap();
    editor.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    let diagnostics = editor.read();
    assert_eq!(
        diagnostics["params"]["diagnostics"],
        json!([]),
        "{diagnostics}"
    );
    for (line, character, expected) in [(0, 1, "limit : Int"), (2, 37, "limit : Int")] {
        let hover = editor.call(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}}),
        );
        let text = hover["contents"]["value"].as_str().unwrap_or("");
        assert!(text.contains(expected), "{line}:{character}: {hover}");
    }
    editor.finish();
}

/// Types inside a body (bn-zgbo8).
#[test]
fn the_editor_follows_names_with_local_types() {
    let mut editor = Client::start("lsp", false);
    editor.call("initialize", json!({"capabilities":{}}));
    editor.notify("initialized", json!({}));
    let dir = tempfile::tempdir().unwrap();
    let uri = format!("file://{}", dir.path().join("p.tes").display());
    let source = "type Row ← Seq Int\nmain(n: Int) → Int ←\n  xs : Row ← [n]\n  add(a: Int, b: Int) → Int ← a + b\n  add(length(xs), n)\n";
    std::fs::write(dir.path().join("p.tes"), source).unwrap();
    editor.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    let diagnostics = editor.read();
    assert_eq!(
        diagnostics["params"]["diagnostics"],
        json!([]),
        "{diagnostics}"
    );
    let at = |line: u64, character: u64| json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}});
    let hover = editor.call("textDocument/hover", at(4, 13));
    let text = hover["contents"]["value"].as_str().unwrap_or("");
    assert!(text.contains("xs :"), "{hover}");
    // The type at `xs`, its use, and the parameter `b` of the local function.
    for ((line, character), expected) in [((2, 8), (0, 5)), ((4, 13), (2, 2)), ((3, 34), (3, 14))] {
        let found = editor.call("textDocument/definition", at(line, character));
        let found = found.get(0).unwrap_or(&found);
        let start = &found["range"]["start"];
        assert_eq!(
            (start["line"].as_u64(), start["character"].as_u64()),
            (Some(expected.0), Some(expected.1)),
            "{line}:{character}: {found}"
        );
    }
    // A written type is not repeated beside the name.
    let hints = editor.call(
        "textDocument/inlayHint",
        json!({"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":9,"character":0}}}),
    );
    assert!(!hints.to_string().contains("\": "), "{hints}");
    editor.finish();
}

#[test]
fn the_editor_marks_every_independent_error() {
    let mut editor = Client::start("lsp", false);
    editor.call("initialize", json!({"capabilities":{}}));
    editor.notify("initialized", json!({}));
    let dir = tempfile::tempdir().unwrap();
    for (uri, source, expected) in [
        (
            "names.tes",
            "a(x: Int) → Int ← gone(x)\nmain(n: Int) → Int ← a(n) + lost(n)\n",
            &[(0, "unknown name 'gone'"), (1, "unknown name 'lost'")][..],
        ),
        (
            "untitled:p",
            "a(x: Int) → Int ← gone(x)\nmain(n: Int) → Int ← a(n) + lost(n)\n",
            &[(0, "unknown name 'gone'"), (1, "unknown name 'lost'")],
        ),
        (
            "types.tes",
            "a(x: Int) → Int ← x + \"\"\nb(x: Int) → Int ← \"\"\nmain(n: Int) → Int ← a(n) + b(n)\n",
            &[(0, "add needs numbers"), (1, "expected result: Int")],
        ),
        (
            "syntax.tes",
            "a(x: Int Int ← x\nmain(n: Int) → Int ← a(n) + lost(n)\n",
            &[(0, "expected ')'"), (1, "unknown name 'lost'")],
        ),
    ] {
        let uri = if uri.ends_with(".tes") {
            let file = dir.path().join(uri);
            std::fs::write(&file, source).unwrap();
            format!("file://{}", file.display())
        } else {
            uri.to_owned()
        };
        editor.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
        );
        let published = editor.read();
        let found = published["params"]["diagnostics"].as_array().unwrap();
        assert_eq!(found.len(), expected.len(), "{published}");
        for (found, (line, message)) in found.iter().zip(expected) {
            assert_eq!(found["range"]["start"]["line"], *line, "{published}");
            assert!(
                found["message"].as_str().unwrap().contains(message),
                "{published}"
            );
        }
    }
    editor.finish();
}

#[test]
fn editor_and_agent_share_the_same_document() {
    let mut c = Client::start("lsp", false);
    let uri = "untitled:α";
    assert_eq!(
        c.rpc("tessera/open", json!({"text":"f(x) ← x"}))["error"]["code"],
        -32002
    );
    let capabilities = c.call("initialize", json!({"capabilities":{}}));
    assert_eq!(
        capabilities["capabilities"]["textDocumentSync"]["change"],
        2
    );
    c.notify("initialized", json!({}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":"𝑓(x) ← x → sort\r\n"}}),
    );
    let diag = c.read();
    assert_eq!(diag["params"]["diagnostics"], json!([]), "{diag}");
    let hover = c.call(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":{"line":0,"character":0}}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Int[]")
    );
    let actions = c.call(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":uri},"context":{}}),
    );
    let edit = &actions[0]["edit"]["documentChanges"][0];
    assert_eq!(edit["textDocument"]["version"], 1, "{actions}");
    assert!(
        edit["edits"][0]["newText"]
            .as_str()
            .unwrap()
            .starts_with("ensures ")
    );
    let change = |version, changes: Value| json!({"textDocument":{"uri":uri,"version":version},"contentChanges":changes});
    let range =
        |start, end| json!({"start":{"line":0,"character":start},"end":{"line":0,"character":end}});
    c.notify(
        "textDocument/didChange",
        change(
            2,
            json!([
                {"range":range(12,16),"text":"reverse"},
                {"range":range(19,19),"text":" → take 2"}
            ]),
        ),
    );
    let diag = c.read();
    assert_eq!(diag["params"]["diagnostics"], json!([]), "{diag}");
    c.notify(
        "textDocument/didChange",
        change(1, json!([{"text":"stale"}])),
    );
    let g = c.call("tessera/inspectGraph", json!({"uri":uri,"version":2}));
    assert_eq!(g["text"], "𝑓(x) ← x → reverse → take 2\r\n");
    assert_eq!(
        c.rpc("tessera/inspectGraph", json!({"uri":uri,"version":1}))["error"]["code"],
        -32801
    );
    c.notify(
        "textDocument/didChange",
        change(3, json!([{"text":"f(x) ← bogus"}])),
    );
    assert_eq!(c.read()["params"]["diagnostics"][0]["severity"], 1);
    assert!(
        c.rpc("tessera/inspectGraph", json!({"uri":uri}))
            .get("error")
            .is_some()
    );
    c.notify(
        "textDocument/didChange",
        change(4, json!([{"text":"f(x) ← x"}])),
    );
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    // A malformed ranged change must not leave the previous program live.
    c.notify(
        "textDocument/didChange",
        change(
            5,
            json!([{"text":"𝑓(x) ← x"},{"range":range(1,1),"text":"x"}]),
        ),
    );
    assert!(
        c.read()["params"]["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("surrogate")
    );
    assert_eq!(
        c.rpc("tessera/run", json!({"uri":uri,"input":[]}))["error"]["code"],
        -32001
    );
    c.notify(
        "textDocument/didChange",
        change(6, json!([{"range":range(0,0),"text":"x"}])),
    );
    assert_eq!(c.read()["params"]["diagnostics"][0]["severity"], 1);
    c.notify(
        "textDocument/didChange",
        change(7, json!([{"text":"f(x) ← x → frequencies"}])),
    );
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    let counts = c.call("tessera/run", json!({"uri":uri,"input":[2,1,2]}));
    assert_eq!(counts["fields"][0][1], json!([[2, 2], [1, 1]]));
    let info = c.call("tessera/inspectGraph", json!({"uri":uri}));
    c.notify("textDocument/didClose", json!({"textDocument":{"uri":uri}}));
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    assert!(
        c.rpc("tessera/inspectGraph", json!({"revision":info["revision"]}))
            .get("error")
            .is_some()
    );
    c.finish();
}

const SPEC: &str = include_str!("../examples/specs/top-three-seven.tes");
#[test]
#[ignore = "requires Lean 4.36.0"]
fn pair_round_trips() {
    let mut c = Client::start("serve", true);
    let open = |text: &str| json!({"text":text,"certify":"graph"});
    c.call("tessera/open", open("f(x) ← x → take 3"));
    c.call("tessera/open", open("f(x) ← x → take 7 → take 3"));
    c.call(
        "tessera/edit",
        json!({"revision":1,"text":"f(x) ← x → take 7 → take 3","certify":"graph"}),
    );
    assert_eq!(
        c.call("tessera/equivalent", json!({"revision":3,"against":2}))["status"],
        "equivalent"
    );
    assert_eq!(
        c.rpc(
            "tessera/promote",
            json!({"revision":3,"expectedHead":1,"preserve":"equivalent"})
        )["error"]["code"],
        -32010
    );
    assert_eq!(
        c.call("tessera/inspectGraph", json!({"revision":3}))["head"],
        1
    );
    assert_eq!(
        c.rpc(
            "tessera/promote",
            json!({"revision":3,"expectedHead":1,"preserve":"typo"})
        )["error"]["code"],
        -32602
    );
    let mut times = vec![];
    for k in 7..38 {
        let spec = tessera::modules::parse("top.tes", SPEC)
            .unwrap()
            .select_spec(None, true)
            .unwrap()
            .header()
            .unwrap()
            .replace('7', &k.to_string());
        // Explicit programs keep the two graphs distinct even above the
        // planner's bounded-ranking cutoff.
        let left = format!(
            "{spec}\nf(x) ←\n  keys ← x → frequencies → keysByCount(desc)\n  ⟨shortlist: keys → take 3 extended: keys → take {k}⟩"
        );
        let right = format!(
            "{spec}\ng(x) ←\n  big ← x → frequencies → keysByCount(desc) → take {k}\n  ⟨shortlist: big → take 3 extended: big⟩"
        );
        let a = c.call("tessera/open", json!({"text":left}));
        let b = c.call("tessera/open", json!({"text":right}));
        assert_ne!(a["revision"], b["revision"]);
        let start = Instant::now();
        let result = c.call(
            "tessera/equivalent",
            json!({"revision":b["revision"],"against":a["revision"]}),
        );
        times.push(start.elapsed());
        assert_eq!(result["status"], "equivalent", "{result}");
        assert_eq!(result["reused"], false);
    }
    times.sort();
    println!(
        "31 independent ranking pairs: median {:?}, p95 {:?}",
        times[15], times[29]
    );
    c.finish();
}
#[test]
#[ignore = "requires Lean 4.36.0"]
fn certified_branch_promotion() {
    let mut c = Client::start("serve", true);
    assert_eq!(
        c.call("tessera/spec", json!({"spec":SPEC}))["status"],
        "complete"
    );
    let local = c.call(
        "tessera/synthesize",
        json!({"spec":SPEC,"strategy":"local","certify":"selection"}),
    );
    let joint = c.call(
        "tessera/synthesize",
        json!({"spec":SPEC,"revision":1,"certify":"selection"}),
    );
    assert_ne!(local["text"], joint["text"]);
    assert_eq!(joint["head"], 1);
    assert_eq!(
        c.call("tessera/certify", json!({"revision":2,"scope":"selection"}))["reused"],
        true
    );
    let compare = c.call(
        "tessera/comparePlans",
        json!({"against":1,"revision":2,"input":[2,7,3,6,4,5,1,2]}),
    );
    assert_eq!(compare["status"], "agree", "{compare}");
    assert_eq!(compare["reference"]["fullRankings"], 1);
    assert_eq!(compare["candidate"]["fullRankings"], 0);
    let changed = c.call(
        "tessera/synthesize",
        json!({"spec":SPEC.replace('7',"8"),"revision":1,"certify":"selection"}),
    );
    assert_eq!(changed["revision"], 3);
    assert!(
        c.rpc("tessera/promote", json!({"revision":3,"expectedHead":1}))["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Contract review")
    );
    let proof = c.call(
        "tessera/equivalent",
        json!({"revision":2,"against":1,"export":true}),
    );
    assert_eq!(proof["status"], "equivalent", "{proof}");
    assert_eq!(proof["reused"], false);
    assert!(
        proof["certificate"]
            .as_str()
            .unwrap()
            .contains("Graph.Pair.checked")
    );
    assert_eq!(
        c.call("tessera/equivalent", json!({"revision":2,"against":3}))["status"],
        "inconclusive"
    );
    let promoted = c.call(
        "tessera/promote",
        json!({"revision":2,"expectedHead":1,"preserve":"equivalent"}),
    );
    assert_eq!(promoted["head"], 2);
    assert_eq!(promoted["equivalence"]["reused"], true);
    assert_eq!(
        c.rpc("tessera/promote", json!({"revision":1,"expectedHead":1}))["error"]["code"],
        -32003
    );
    let check = c.call("tessera/check", json!({"revision":2}));
    assert!(check["checked"].as_u64().unwrap() > 0);
    assert_eq!(c.call("tessera/check", json!({"revision":2}))["checked"], 0);
    c.finish();
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn session_round_trips() {
    let mut c = Client::start("serve", true);
    let start = Instant::now();
    let first = c.call(
        "tessera/synthesize",
        json!({"spec":SPEC,"certify":"selection"}),
    );
    println!("first certification {:?}", start.elapsed());
    let mut id = first["revision"].as_u64().unwrap();
    for mode in ["edit", "synthesize"] {
        let mut times = vec![];
        for k in 8..39 {
            let start = Instant::now();
            let result = if mode == "edit" {
                c.call("tessera/edit",json!({"revision":id,"text":first["text"].as_str().unwrap().replace('7',&k.to_string()),"certify":"selection"}))
            } else {
                c.call("tessera/synthesize",json!({"revision":id,"spec":SPEC.replace('7',&k.to_string()),"certify":"selection"}))
            };
            times.push(start.elapsed());
            id += 1;
            assert_eq!(result["revision"], id);
            assert_eq!(result["selectionCertified"], true);
            assert!(result["sharedNodes"].as_u64().unwrap() >= 2);
        }
        times.sort();
        println!(
            "{mode}: 31 round trips, median {:?}, p95 {:?}",
            times[15], times[29]
        );
    }
    c.finish();
}
#[path = "service/optimizer.rs"]
mod optimizer;
#[path = "service/program.rs"]
mod program;
#[path = "service/refine.rs"]
mod refine;

#[test]
fn editor_reads_typed_composite_and_specification_documents() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let open = |c: &mut Client, uri: &str, text: &str| {
        c.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
        );
        let diag = c.read();
        let hover = c.call(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri},"position":{"line":0,"character":0}}),
        );
        (
            diag["params"]["diagnostics"].clone(),
            hover["contents"]["value"].as_str().unwrap_or("").to_owned(),
        )
    };
    // Array signature: composite frontend, type in hover.
    let (diag, hover) = open(
        &mut c,
        "file:///mm.tes",
        "multiply(a, b) : Matrix Int m k × Matrix Int k n → Matrix Int m n ← a @ b\n",
    );
    assert_eq!(diag, json!([]), "{diag}");
    assert!(
        hover.contains("multiply : Matrix Int m k × Matrix Int k n → Matrix Int m n"),
        "{hover}"
    );
    // Indexed reduction and stages: composite frontend.
    let (diag, hover) = open(
        &mut c,
        "file:///d.tes",
        "t(r) ←\n  c ← r → windowSum 2\n  ∑i,j (c[i] - c[j])²\n",
    );
    assert_eq!(diag, json!([]), "{diag}");
    assert!(hover.starts_with("Type: Vec Int n →"), "{hover}");
    // Errors in a typed program point at their line.
    let (diag, _) = open(
        &mut c,
        "file:///bad.tes",
        "# typed\nf(x) : Matrix F64 n d → Matrix F64 n d ← x → sqrtt\n",
    );
    assert_eq!(diag[0]["range"]["start"]["line"], 1, "{diag}");
    // Specifications: verdict in hover, ambiguity as a warning.
    let (diag, hover) = open(
        &mut c,
        "file:///ok.tes",
        include_str!("../examples/specs/smallest-three.tes"),
    );
    assert_eq!(diag, json!([]), "{diag}");
    assert!(hover.starts_with("Complete:"), "{hover}");
    let (diag, _) = open(
        &mut c,
        "file:///loose.tes",
        include_str!("../examples/specs/smallest-pair.tes"),
    );
    assert_eq!(diag[0]["severity"], 2, "{diag}");
    // Plain programs keep revision details and gain the signature.
    let (diag, hover) = open(&mut c, "file:///p.tes", "f(xs) ← xs → sort\n");
    assert_eq!(diag, json!([]), "{diag}");
    assert!(hover.starts_with("Type: Vec Int n → Vec Int n"), "{hover}");
    assert!(hover.contains("Revision"), "{hover}");
    c.finish();
}

#[test]
fn editor_offers_nfc_fixes_with_utf16_ranges_for_lf_and_crlf() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    for (uri, newline) in [("untitled:lf", "\n"), ("untitled:crlf", "\r\n")] {
        let src = format!("## sum{newline}𝑓(cafe\u{301}) ← sum café{newline}");
        let expected = json!({"start":{"line":1,"character":3},"end":{"line":1,"character":8}});
        c.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":7,"text":src}}),
        );
        let issues = c.read();
        let diag = &issues["params"]["diagnostics"][0];
        assert_eq!(diag["range"], expected, "{issues}");
        assert_eq!(diag["severity"], 1);
        assert!(
            diag["message"]
                .as_str()
                .unwrap()
                .contains("replace with 'café'")
        );

        let actions = c.call(
            "textDocument/codeAction",
            json!({
                "textDocument":{"uri":uri},"range":expected,
                "context":{"only":["quickfix"],"diagnostics":[diag]}
            }),
        );
        assert_eq!(actions.as_array().unwrap().len(), 1, "{actions}");
        assert_eq!(actions[0]["kind"], "quickfix");
        let doc = &actions[0]["edit"]["documentChanges"][0];
        assert_eq!(doc["textDocument"]["version"], 7);
        let edit = &doc["edits"][0];
        assert_eq!(edit["range"], expected);
        assert_eq!(edit["newText"], "café");
        c.notify(
            "textDocument/didChange",
            json!({
                "textDocument":{"uri":uri,"version":8},
                "contentChanges":[{"range":edit["range"],"text":edit["newText"]}]
            }),
        );
        assert_eq!(c.read()["params"]["diagnostics"], json!([]));
        let use_pos = "𝑓(café) ← sum ".encode_utf16().count();
        let location = c.call(
            "textDocument/definition",
            json!({
                "textDocument":{"uri":uri},"position":{"line":1,"character":use_pos}
            }),
        );
        assert_eq!(location["range"]["start"], expected["start"]);
        assert_eq!(location["range"]["end"]["character"], 7);
        c.notify(
            "textDocument/didChange",
            json!({
                "textDocument":{"uri":uri,"version":9},
                "contentChanges":[{"text":format!("# comment{newline}𝑓\u{61c}(x) ← x")}]
            }),
        );
        let issues = c.read();
        let diag = &issues["params"]["diagnostics"][0];
        assert_eq!(
            diag["range"],
            json!({"start":{"line":1,"character":2},"end":{"line":1,"character":3}})
        );
        assert!(diag["message"].as_str().unwrap().contains("U+061C"));
    }
    c.finish();
}

#[test]
fn editor_warns_of_confusables_without_merging_bindings() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let uri = "untitled:lookalikes";
    let src = "A(xs) ← sum xs\nΑ(xs) ← length xs\nf(xs) ← ⟨sum: A xs ∥ count: Α xs⟩";
    let graph = tessera::parse(src).unwrap();
    assert_eq!(
        graph.run(vec![10, 20], false).unwrap(),
        "⟨sum: 30, count: 2⟩"
    );
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":src}}),
    );
    let message = c.read();
    let issues = message["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0]["severity"], 2);
    assert_eq!(issues[0]["range"]["start"], json!({"line":1,"character":0}));
    assert_eq!(issues[0]["range"]["end"], json!({"line":1,"character":1}));
    assert!(
        issues[0]["message"]
            .as_str()
            .unwrap()
            .contains("'Α' is visually confusable with 'A'")
    );

    let separate = "a(p) ← sum p\nb(ρ) ← length ρ\nf(xs) ← a xs + b xs";
    assert!(tessera::names::confusables(separate).is_empty());
    assert_eq!(tessera::names::confusables("f(p, ρ) ← p + ρ").len(), 1);
    assert_eq!(
        tessera::names::confusables("f(xs) ← (p, ρ) ↦ p + ρ").len(),
        1
    );
    assert!(tessera::names::confusables("f(p) ← (ρ) ↦ ρ").is_empty());
    c.finish();
}

#[test]
fn editor_resolves_unsaved_imports_and_clears_dependent_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("two roots");
    std::fs::create_dir(&root).unwrap();
    let uri = |name: &str| format!("file://{}", root.join(name).display()).replace(' ', "%20");
    let app = "use api (μ as score)\nuse other (μ as alternate)\nmain(α) ← ⟨one: score α ∥ two: alternate α⟩";
    let leaf = "## From disk\npub μ(x) : Vec Int n → Int ← sum x";
    for (name, source) in [
        ("app.tes", app),
        ("api.tes", "pub use leaf (μ)"),
        ("leaf.tes", leaf),
        ("other.tes", "pub μ(x) ← length x"),
    ] {
        std::fs::write(root.join(name), source).unwrap();
    }
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let open = |c: &mut Client, name: &str, src: &str| {
        c.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri(name),"version":1,"text":src}}),
        );
        let msg = c.read();
        assert_eq!(msg["params"]["diagnostics"], json!([]), "{msg}");
    };
    open(&mut c, "app.tes", app);
    std::fs::create_dir(root.join("unrelated")).unwrap();
    std::fs::write(root.join("unrelated/leaf.tes"), leaf).unwrap();
    std::fs::write(
        root.join("unrelated/app.tes"),
        "use leaf (μ)\nmain(x) ← μ x",
    )
    .unwrap();
    open(&mut c, "unrelated/app.tes", "use leaf (μ)\nmain(x) ← μ x");
    let cursor = |word: &str| {
        let text = app.lines().nth(2).unwrap();
        let col = text[..text.find(word).unwrap()].encode_utf16().count();
        json!({"textDocument":{"uri":uri("app.tes")},"position":{"line":2,"character":col}})
    };
    for (word, file) in [("score", "leaf.tes"), ("alternate", "other.tes")] {
        let location = c.call("textDocument/definition", cursor(word));
        assert_eq!(location["uri"], uri(file));
        assert_eq!(location["range"]["end"]["character"], 5);
    }
    open(
        &mut c,
        "leaf.tes",
        &format!("\n{}", leaf.replace("From disk", "Unsaved docs")),
    );
    let h = c.call("textDocument/hover", cursor("score"));
    let body = h["contents"]["value"].as_str().unwrap();
    assert!(
        body.contains("Unsaved docs") && body.contains("score(x: Vec Int n) → Int"),
        "{body}"
    );
    assert_eq!(
        c.call("textDocument/definition", cursor("score"))["range"]["start"]["line"],
        2
    );
    c.notify("textDocument/didChange",json!({"textDocument":{"uri":uri("leaf.tes"),"version":2},"contentChanges":[{"text":"pub renamed(x) ← sum x"}]}));
    assert_eq!(c.read()["params"]["uri"], uri("leaf.tes"));
    let error = c.read();
    assert_eq!(error["params"]["uri"], uri("app.tes"));
    assert_eq!(error["params"]["diagnostics"][0]["severity"], 1);
    let unaffected=c.call("textDocument/definition",json!({"textDocument":{"uri":uri("unrelated/app.tes")},"position":{"line":1,"character":10}}));
    assert_eq!(unaffected["uri"], uri("unrelated/leaf.tes"));
    c.notify(
        "textDocument/didClose",
        json!({"textDocument":{"uri":uri("leaf.tes")}}),
    );
    assert_eq!(c.read()["params"]["uri"], uri("leaf.tes"));
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    assert!(
        c.call("textDocument/hover", cursor("score"))
            .to_string()
            .contains("From disk")
    );
    std::fs::remove_file(root.join("leaf.tes")).unwrap();
    c.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes":[{"uri":uri("leaf.tes"),"type":3}]}),
    );
    assert_eq!(c.read()["params"]["diagnostics"][0]["severity"], 1);
    std::fs::write(root.join("leaf.tes"), leaf).unwrap();
    c.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes":[{"uri":uri("leaf.tes"),"type":1}]}),
    );
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    c.finish();
}

#[test]
fn editor_reports_prelude_shadow_and_serves_std_source() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(&file, "main(xs) ← xs").unwrap();
    let uri = format!("file://{}", file.display());
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let source = "use std.array (sum as total)\nlength(xs) ← total xs\nmain(xs) ← length xs";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    let diagnostics = &c.read()["params"]["diagnostics"];
    assert_eq!(diagnostics.as_array().unwrap().len(), 1, "{diagnostics}");
    let warning = &diagnostics[0];
    assert_eq!(warning["severity"], 2);
    assert_eq!(warning["range"]["start"], json!({"line":1,"character":0}));
    assert_eq!(warning["range"]["end"], json!({"line":1,"character":6}));
    let position = json!({"textDocument":{"uri":uri},"position":{"line":1,"character":15}});
    let dest = c.call("textDocument/definition", position.clone());
    let std_uri = dest["uri"].as_str().unwrap();
    assert!(std_uri.starts_with("tessera-std:/"));
    assert_eq!(dest["range"]["start"], json!({"line":1,"character":4}));
    let hover = c.call("textDocument/hover", position);
    assert!(hover.to_string().contains("checked arithmetic"));
    let embedded = c.call("tessera/stdSource", json!({"uri":std_uri}));
    assert!(embedded.as_str().unwrap().contains("pub total(xs)"));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":std_uri,"version":1,"text":"opened with stale content"}}),
    );
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    c.notify(
        "textDocument/didChange",
        json!({"textDocument":{"uri":std_uri,"version":2},"contentChanges":[{"text":"edited content"}]}),
    );
    assert_eq!(
        c.call("tessera/stdSource", json!({"uri":std_uri})),
        embedded
    );
    c.finish();
}

#[test]
fn editor_navigates_and_renames_names() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let uri = "file:///stats.tes";
    let text = "mean ← sum ÷ length\nvariance(xs) ←\n  μ ← mean xs  # μ\n  mean ((xs - μ)²)\nstats ← ⟨mean: mean ∥ variance: variance⟩\n";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":7,"text":text}}),
    );
    c.read();
    let at = |line, character| json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}});
    // `μ` is one UTF-16 unit; the call to mean on line 2 starts at 6.
    let def = c.call("textDocument/definition", at(2, 7));
    assert_eq!(
        def["range"]["start"],
        json!({"line":0,"character":0}),
        "{def}"
    );
    let refs = c.call("textDocument/references", at(0, 1));
    assert_eq!(refs.as_array().unwrap().len(), 4, "{refs}");
    let local = c.call("textDocument/documentHighlight", at(3, 14));
    assert_eq!(local.as_array().unwrap().len(), 2, "{local}");
    assert_eq!(local[0]["kind"], 3);
    assert_eq!(
        c.call("textDocument/prepareRename", at(4, 10))["placeholder"],
        Value::Null,
        "field keys are not renameable"
    );
    let mut p = at(0, 0);
    p["newName"] = json!("average");
    let edit = c.call("textDocument/rename", p.clone());
    let change = &edit["documentChanges"][0];
    assert_eq!(change["textDocument"]["version"], 7);
    assert_eq!(change["edits"].as_array().unwrap().len(), 4, "{edit}");
    p["newName"] = json!("variance");
    assert_eq!(c.rpc("textDocument/rename", p)["error"]["code"], -32803);
    c.finish();
}

#[test]
fn editor_formatting_adds_missing_imports() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let uri = "file:///imports.tes";
    let source = "main(n: Int) → Seq Int ← range(0, n)\n";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let edits = c.call(
        "textDocument/formatting",
        json!({"textDocument":{"uri":uri}}),
    );
    let text = edits[0]["newText"].as_str().unwrap();
    assert!(text.starts_with("use std.seq (range)\n\n"), "{edits}");
    c.finish();
}

#[test]
fn editor_recovers_ranges_after_an_incomplete_expression() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let uri = "file:///incomplete.tes";
    let broken = "broken ← apply(\"😀\",";
    let source = format!("{broken}\r\nnext(𝑥) ← sum(\r\n𝑥)\r\n");
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":4,"text":source}}),
    );
    let diag = c.read();
    let issues = diag["params"]["diagnostics"].as_array().unwrap();
    let end = json!({"line":0,"character":broken.encode_utf16().count()});
    assert_eq!(issues.len(), 1, "{diag}");
    assert_eq!(issues[0]["range"], json!({"start":end,"end":end}));
    assert!(
        issues[0]["message"]
            .as_str()
            .unwrap()
            .contains("expression")
    );
    assert_eq!(
        c.call(
            "textDocument/formatting",
            json!({"textDocument":{"uri":uri}})
        ),
        json!([])
    );

    let at = json!({"textDocument":{"uri":uri},"position":{"line":2,"character":0}});
    let highlights = c.call("textDocument/documentHighlight", at.clone());
    assert_eq!(
        highlights,
        json!([
            {"range":{"start":{"line":1,"character":5},"end":{"line":1,"character":7}},"kind":3},
            {"range":{"start":{"line":2,"character":0},"end":{"line":2,"character":2}},"kind":2}
        ])
    );
    let mut rename = at;
    rename["newName"] = json!("value");
    let result = c.call("textDocument/rename", rename);
    let change = &result["documentChanges"][0];
    assert_eq!(change["textDocument"]["version"], 4);
    let edits = change["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 2);
    for (edit, highlight) in edits.iter().zip(highlights.as_array().unwrap()) {
        assert_eq!(edit["range"], highlight["range"]);
        assert_eq!(edit["newText"], "value");
    }

    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), &source).unwrap();
    let format = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("fmt")
        .arg(file.path())
        .output()
        .unwrap();
    assert!(!format.status.success());
    assert_eq!(std::fs::read_to_string(file.path()).unwrap(), source);
    let rename = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("rename")
        .arg(file.path())
        .args(["3:1", "value"])
        .output()
        .unwrap();
    assert!(rename.status.success(), "{:?}", rename);
    assert_eq!(
        std::fs::read_to_string(file.path()).unwrap(),
        source.replace('𝑥', "value")
    );
    c.finish();
}

#[test]
fn editor_shows_inferred_types_of_names() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let uri = "file:///typed.tes";
    let text = "f(x, w) : Matrix F64 n d × Matrix F64 d h → Matrix F64 n h ←\n  z ← x @ w\n  z / ((1.0 + z²) → sqrt)\n";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
    );
    c.read();
    let hints = c.call(
        "textDocument/inlayHint",
        json!({"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":4,"character":0}}}),
    );
    let labels: Vec<(u64, u64, &str)> = hints
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["position"]["line"].as_u64().unwrap(),
                h["position"]["character"].as_u64().unwrap(),
                h["label"].as_str().unwrap(),
            )
        })
        .collect();
    // The signature already shows the parameter types.
    assert_eq!(labels, [(1, 3, ": Matrix F64 n h")], "{hints}");
    let hover = c.call(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":{"line":2,"character":2}}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .starts_with("z : Matrix F64 n h"),
        "{hover}"
    );
    let uri = "file:///ranges.tes";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":"f(xs) ←\n  ys ← xs → positive\n  sum ys\n"}}),
    );
    c.read();
    let hover = c.call(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":{"line":2,"character":7}}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .starts_with("ys : Vec Int[1..] positive(xs)"),
        "{hover}"
    );
    c.finish();
}

#[test]
fn editor_reports_lexical_problems_and_accepts_module_syntax() {
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    // An unterminated string points at its opener; `#` inside it is content.
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":"file:///lex.tes","version":1,"text":"μ ← \"a#b\nf(xs) ← xs\n"}}),
    );
    let diag = c.read();
    let d = &diag["params"]["diagnostics"];
    assert_eq!(d.as_array().unwrap().len(), 1, "{diag}");
    assert_eq!(
        d[0]["range"]["start"],
        json!({"line":0,"character":4}),
        "{diag}"
    );
    assert!(
        d[0]["message"]
            .as_str()
            .unwrap()
            .contains("unterminated string")
    );
    // Module syntax: no false parser errors, documentation in hover.
    let uri = "file:///spread.tes";
    let text = "use super.basic (mean)\n\n## Population variance.\npub variance(xs)\n  : Vec F64 n\n  → F64\n  spec\n    requires n > 0\n  ←\n    μ ← mean xs\n    mean ((xs - μ)²)\n";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
    );
    let diag = c.read();
    assert_eq!(diag["params"]["diagnostics"], json!([]), "{diag}");
    let hover = c.call(
        "textDocument/hover",
        json!({"textDocument":{"uri":uri},"position":{"line":3,"character":6}}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .starts_with("Population variance."),
        "{hover}"
    );
    c.finish();
}

#[test]
fn hover_shows_effects_for_local_and_imported_definitions() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    let app =
        "use std.fs (readText as fetch)\npub load(path)\n  effects\n    fs.read\n  ← fetch(path)\n";
    std::fs::write(&entry, app).unwrap();
    let uri = format!("file://{}", entry.display());
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":app}}),
    );
    client.read();
    for (line, character, bound) in [(1, 5, "{fs.read}"), (4, 5, "none")] {
        let hover = client.call(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}}),
        );
        let value = hover["contents"]["value"].as_str().unwrap();
        assert!(value.contains("Inferred effects: {fs.read}"), "{value}");
        assert!(value.contains("Possible suspension:"), "{value}");
        assert!(
            value.contains("fs.read:") && value.contains("readText at"),
            "{value}"
        );
        assert!(
            value.contains(&format!("Declared effects: {bound}")),
            "{value}"
        );
    }
    client.finish();
}

#[test]
fn provider_backed_helpers_are_checked_at_call_sites() {
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    // A helper beside `main`, and a library file whose last definition
    // would otherwise be linked as an entry.
    for (name, text) in [
        (
            "app.tes",
            "use std.io (printOrFail as print)\n\nnotice() ← print(\"once\")\n\nmain(x) : Int → Int ← x + 1\n",
        ),
        (
            "lib.tes",
            "use std.io (printOrFail as print)\n\npub publish(text) ← text → print\n",
        ),
    ] {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        let uri = format!("file://{}", path.display());
        client.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
        );
        let published = client.read();
        assert_eq!(published["method"], "textDocument/publishDiagnostics");
        assert_eq!(published["params"]["diagnostics"], json!([]), "{name}");
    }
    client.finish();
}

#[test]
fn editor_checks_a_standard_library_checkout() {
    // A checkout of `stdlib/1`, edited in place.
    let dir = tempfile::tempdir().unwrap();
    let mut pending = vec![std::path::PathBuf::from("stdlib/1")];
    while let Some(from) = pending.pop() {
        let to = dir.path().join(&from);
        std::fs::create_dir_all(&to).unwrap();
        for item in std::fs::read_dir(&from).unwrap().flatten() {
            if item.path().is_dir() {
                pending.push(item.path());
            } else {
                std::fs::copy(item.path(), to.join(item.file_name())).unwrap();
            }
        }
    }
    let edition = dir.path().canonicalize().unwrap().join("stdlib/1");
    let stats = edition.join("stats.tes");
    let text = std::fs::read_to_string(&stats).unwrap();
    let uri = format!("file://{}", stats.display());
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
    );
    let published = client.read();
    assert_eq!(published["params"]["diagnostics"], json!([]));
    // `array.sum` leads to the checkout, not to the embedded copy.
    let line = text.lines().position(|l| l.contains("array.sum")).unwrap();
    let character = text.lines().nth(line).unwrap().find("sum").unwrap();
    let location = client.call(
        "textDocument/definition",
        json!({"textDocument":{"uri":uri},"position":{"line":line,"character":character}}),
    );
    let target = location["uri"].as_str().unwrap();
    assert!(
        target.starts_with(&format!("file://{}/", edition.display())),
        "{location}"
    );
    // Resolution errors in the edited buffer are still reported.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument":{"uri":uri,"version":2},
            "contentChanges":[{"text":format!("use super.missing as gone\n{text}")}]
        }),
    );
    let published = client.read();
    let diagnostics = published["params"]["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|d| d["message"].as_str().unwrap().contains("missing")),
        "{published}"
    );
    client.finish();
}

#[test]
fn hover_explains_simulation_scenarios() {
    let source = std::fs::read_to_string("examples/persistent-store.tes").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("store.tes");
    std::fs::write(&file, &source).unwrap();
    let uri = format!("file://{}", file.display());
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    client.read();
    let lines: Vec<&str> = source.lines().collect();
    let first = lines.iter().position(|l| l.starts_with("sim ")).unwrap();
    let mut hover = |needle: &str, nth: usize| {
        let (line, col) = lines[first..]
            .iter()
            .enumerate()
            .flat_map(|(i, l)| l.match_indices(needle).map(move |(c, _)| (first + i, c)))
            .nth(nth)
            .unwrap();
        let answer = client.call(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri},"position":{"line":line,"character":col}}),
        );
        answer["contents"]["value"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    };
    for (needle, nth, expected) in [
        ("sim ", 0, "scenario keyword"),
        ("setup", 0, "scenario section"),
        ("model", 0, "files/2"),
        ("next", 0, "next admitted occurrence"),
        ("replaceFileAtomic", 0, "operation selector"),
        ("restart()", 0, "new epoch"),
        ("durableFile", 0, "expect inspector"),
        // `main(...)` hovers as `main`; its result names the binding's type.
        ("main", 0, "→ Result Reply StoreError"),
        ("saved", 0, "saved : Result Reply StoreError"),
        ("saved", 1, "outcome of this run's `main(...)`"),
    ] {
        let value = hover(needle, nth);
        assert!(value.contains(expected), "{needle} #{nth}: {value}");
    }
    client.finish();
}

#[test]
fn editor_warns_of_hidden_preconditions_and_declares_them() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.tes");
    let text = "pub top(xs) ← xs → take 3\n\npub mean(xs) ← sum xs ÷ length xs\n\nhalf(xs) ← sum xs ÷ length xs\n";
    std::fs::write(&file, text).unwrap();
    let uri = format!("file://{}", file.display());
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
    );
    let published = client.read();
    // Public definitions only: a private helper's callers see its body.
    // `top` can declare its precondition. A spec on `mean` would stop its
    // callers from checking, so it is information with no fix.
    let diagnostics = published["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(diagnostics.len(), 2, "{published}");
    let mean = &diagnostics[1];
    assert_eq!(
        (
            mean["severity"].clone(),
            mean["range"]["start"]["line"].clone()
        ),
        (json!(3), json!(2))
    );
    assert!(
        mean["message"]
            .as_str()
            .unwrap()
            .contains("unless `requires xs nonempty`")
    );
    let diagnostics = vec![diagnostics[0].clone()];
    assert_eq!(diagnostics[0]["severity"], 2);
    assert_eq!(diagnostics[0]["range"]["start"]["character"], 4);
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .unwrap()
            .contains("declare `requires xs length ≥ 3`"),
        "{published}"
    );
    let actions = client.call(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":uri},"range":diagnostics[0]["range"],
            "context":{"diagnostics":diagnostics,"only":["quickfix"]}}),
    );
    let fix = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Declare `requires xs length ≥ 3`")
        .unwrap_or_else(|| panic!("{actions}"));
    let edit = &fix["edit"]["documentChanges"][0]["edits"][0];
    let lines: Vec<&str> = text.split('\n').collect();
    let start = &edit["range"]["start"];
    let end = &edit["range"]["end"];
    assert_eq!(start["line"], end["line"]);
    let line = start["line"].as_u64().unwrap() as usize;
    let unit = |c: &Value| {
        let units = c.as_u64().unwrap() as usize;
        lines[line]
            .char_indices()
            .map(|(at, _)| at)
            .chain([lines[line].len()])
            .find(|&at| lines[line][..at].encode_utf16().count() == units)
            .unwrap()
    };
    let (from, to) = (unit(&start["character"]), unit(&end["character"]));
    let mut fixed = lines.clone();
    let replaced = format!(
        "{}{}{}",
        &lines[line][..from],
        edit["newText"].as_str().unwrap(),
        &lines[line][to..]
    );
    fixed[line] = &replaced;
    let fixed = fixed.join("\n");
    assert!(
        fixed.starts_with("pub top(xs)\n  spec\n    requires xs length ≥ 3\n  ← xs → take 3\n")
    );
    // `mean` offers no fix.
    let line_two = json!({"start":{"line":2,"character":0},"end":{"line":2,"character":0}});
    let actions = client.call(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":uri},"range":line_two,"context":{"diagnostics":[],"only":["quickfix"]}}),
    );
    assert_eq!(actions, json!([]));
    client.notify(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":fixed}]}),
    );
    let published = client.read();
    let left: Vec<_> = published["params"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["severity"].clone())
        .collect();
    assert_eq!(left, [json!(3)], "{published}");
    client.finish();
}

#[test]
fn no_suspend_lsp_rechecks_calls_when_a_provider_adapter_changes() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    let adapter = dir.path().join("adapter.tes");
    let app = "use adapter (fetch)\npub main() : () → Seq (Result String IOError)\n  noSuspend\n  ← map(fetch, [\"data\"])\n";
    let pure = "pub fetch(path) : String → Result String IOError ← Ok(path)\n";
    let provider = "use std.fs (tryReadText)\npub fetch(path) : String → Result String IOError ← tryReadText(path)\n";
    std::fs::write(&entry, app).unwrap();
    std::fs::write(&adapter, pure).unwrap();
    let entry_uri = format!("file://{}", entry.display());
    let adapter_uri = format!("file://{}", adapter.display());
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":entry_uri,"version":1,"text":app}}),
    );
    let opened = client.read();
    assert_eq!(opened["params"]["diagnostics"], json!([]), "{opened}");
    let hover = client.call(
        "textDocument/hover",
        json!({"textDocument":{"uri":entry_uri},"position":{"line":1,"character":5}}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("noSuspend: verified"),
        "{hover}"
    );

    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":adapter_uri,"version":1,"text":provider}}),
    );
    let update = [client.read(), client.read()]
        .into_iter()
        .find(|event| event["params"]["uri"] == entry_uri)
        .unwrap();
    let issue = &update["params"]["diagnostics"][0];
    assert_eq!(issue["range"]["start"]["line"], 2, "{issue}");
    let message = issue["message"].as_str().unwrap();
    for part in [
        "noSuspend",
        "fs.read",
        "map at",
        "adapter.tes",
        "tryReadText at",
    ] {
        assert!(message.contains(part), "{message}");
    }
    client.finish();
}

#[test]
fn hover_follows_named_and_namespace_reexports_to_the_current_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.tes");
    let bridge = dir.path().join("bridge.tes");
    let api = dir.path().join("api.tes");
    std::fs::write(&origin, "## Disk documentation.\npub stillMissing(xs) : Vec Int n → Int\n  spec\n    requires n > 0\n  ← ?\n").unwrap();
    std::fs::write(&bridge, "pub use origin (stillMissing as measure)").unwrap();
    let text = "use bridge as stats\npub compute(xs) ← stats.measure xs\n";
    std::fs::write(&api, text).unwrap();
    let uri = format!("file://{}", api.display());
    let origin_uri = format!("file://{}", origin.display());
    let mut client = Client::start("lsp", false);
    client.call("initialize", json!({"capabilities":{}}));
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
    );
    client.read();
    let params = json!({"textDocument":{"uri":uri},"position":{"line":1,"character":25}});
    let first = client.call("textDocument/hover", params.clone());
    let first = first["contents"]["value"].as_str().unwrap();
    for expected in [
        "Disk documentation.",
        "stats.measure",
        "measure@",
        "stillMissing@",
        "requires n > 0",
        "implementation missing",
    ] {
        assert!(first.contains(expected), "{first}");
    }
    client.notify("textDocument/didOpen", json!({"textDocument":{"uri":origin_uri,"version":1,"text":"\n## Buffer documentation.\npub stillMissing(xs) : Vec Int n → Int ← length xs\n"}}));
    assert_eq!(client.read()["params"]["uri"], origin_uri);
    assert_eq!(client.read()["params"]["uri"], uri);
    let second = client.call("textDocument/hover", params.clone());
    let second = second["contents"]["value"].as_str().unwrap();
    assert!(second.starts_with("Buffer documentation."), "{second}");
    assert!(
        !second.contains("implementation missing")
            && !second.contains(first.lines().last().unwrap()),
        "{second}"
    );
    let location = client.call("textDocument/definition", params);
    assert_eq!(location["uri"], origin_uri);
    assert_eq!(location["range"]["start"]["line"], 2);
    client.finish();
}

#[test]
fn editor_completes_scope_imports_and_module_exports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let uri = |name: &str| format!("file://{}", root.join(name).display());
    std::fs::write(
        root.join("stats.tes"),
        "pub mean(xs) : Vec Int n → Int ← sum xs\npub total(xs) ← sum xs\nhelper(xs) ← xs",
    )
    .unwrap();
    // Still being typed: an open import list and a body ending in `s.`.
    let app = "use stats as s\nuse stats (me\nmain(values) ←\n  μ ← s.mean values\n  s.\n";
    std::fs::write(root.join("app.tes"), app).unwrap();
    let mut c = Client::start("lsp", false);
    let init = c.call("initialize", json!({"capabilities":{}}));
    assert_eq!(
        init["capabilities"]["completionProvider"]["triggerCharacters"],
        json!(["."])
    );
    c.notify("initialized", json!({}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri("app.tes"),"version":1,"text":app}}),
    );
    c.read();
    let mut labels = |line: usize, character: usize| {
        let items = c.call(
            "textDocument/completion",
            json!({"textDocument":{"uri":uri("app.tes")},"position":{"line":line,"character":character}}),
        );
        let mut out: Vec<String> = items
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["label"].as_str().unwrap().to_owned())
            .collect();
        out.sort();
        (out, items)
    };
    // Public names only, with signatures where declared.
    let (names, items) = labels(1, 13);
    assert_eq!(names, ["mean", "total"], "{items}");
    let mean = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["label"] == "mean")
        .unwrap();
    assert_eq!(mean["detail"], ": Vec Int n → Int");
    assert_eq!(labels(4, 4).0, ["mean", "total"]);
    // In a body: parameters, earlier bindings, imports, prelude and keywords.
    let (names, _) = labels(4, 2);
    for want in ["values", "μ", "s", "main", "sum", "match"] {
        assert!(
            names.iter().any(|n| n == want),
            "{want} missing from {names:?}"
        );
    }
    // A binding is not in scope on its own line.
    assert!(!labels(3, 4).0.iter().any(|n| n == "μ"));
    c.finish();
}

#[test]
fn editor_renames_public_names_across_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let uri = |name: &str| format!("file://{}", root.join(name).display());
    let basic = "pub mean(xs) ← sum xs ÷ length xs\nhelper(xs) ← mean xs\n";
    let app = "use reexport (mean)\nuse basic (mean as μ)\nuse basic as b\nmain(xs) ← ⟨a: mean xs ∥ c: μ xs ∥ d: b.mean xs⟩\n";
    for (name, source) in [
        ("basic.tes", basic),
        ("reexport.tes", "pub use basic (mean)\n"),
        ("app.tes", app),
        (
            "other.tes",
            "use basic (mean)\naverage(xs) ← xs\nmain(xs) ← mean (average xs)\n",
        ),
    ] {
        std::fs::write(root.join(name), source).unwrap();
    }
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    for (name, source) in [("basic.tes", basic), ("app.tes", app)] {
        c.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri(name),"version":1,"text":source}}),
        );
        let msg = c.read();
        // `mean` may warn of its undeclared precondition, but nothing fails.
        let errors = msg["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["severity"] == 1)
            .count();
        assert_eq!(errors, 0, "{msg}");
    }
    let at = json!({"textDocument":{"uri":uri("basic.tes")},"position":{"line":0,"character":5}});
    let refs = c.call(
        "textDocument/references",
        json!({"textDocument":at["textDocument"],"position":at["position"],"context":{"includeDeclaration":true}}),
    );
    let mut files: Vec<(String, u64)> = refs
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let u = r["uri"].as_str().unwrap();
            (
                u.rsplit('/').next().unwrap().to_owned(),
                r["range"]["start"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    files.sort();
    let want: Vec<(String, u64)> = [
        ("app.tes", 0),
        ("app.tes", 1),
        ("app.tes", 3),
        ("app.tes", 3),
        ("basic.tes", 0),
        ("basic.tes", 1),
        ("other.tes", 0),
        ("other.tes", 2),
        ("reexport.tes", 0),
    ]
    .iter()
    .map(|(f, l)| (f.to_string(), *l))
    .collect();
    assert_eq!(files, want, "{refs}");
    // `average` already names something in other.tes.
    let refused = c.rpc(
        "textDocument/rename",
        json!({"textDocument":at["textDocument"],"position":at["position"],"newName":"average"}),
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("other.tes"),
        "{refused}"
    );
    let edit = c.call(
        "textDocument/rename",
        json!({"textDocument":at["textDocument"],"position":at["position"],"newName":"avg"}),
    );
    let changes = edit["documentChanges"].as_array().unwrap();
    let by_file = |name: &str| {
        changes
            .iter()
            .find(|c| c["textDocument"]["uri"] == uri(name))
            .unwrap_or_else(|| panic!("no edit for {name}: {edit}"))
    };
    assert_eq!(by_file("basic.tes")["textDocument"]["version"], 1);
    assert_eq!(
        by_file("reexport.tes")["textDocument"]["version"],
        json!(null)
    );
    let app_edits = by_file("app.tes")["edits"].as_array().unwrap();
    // Not the alias μ, not the namespace b: only `mean` itself.
    assert_eq!(app_edits.len(), 4, "{edit}");
    // `b.mean`: the member only, after the namespace and its dot.
    let line = app.lines().nth(3).unwrap();
    let col = line[..line.find("b.mean").unwrap() + 2]
        .encode_utf16()
        .count();
    let member = app_edits
        .iter()
        .find(|e| e["range"]["start"]["character"] == col);
    assert_eq!(
        member.unwrap()["range"]["end"]["character"],
        col + 4,
        "{edit}"
    );
    c.finish();
}

#[test]
fn editor_fills_a_specified_hole_with_a_checked_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("selection.tes");
    let source = "## Three smallest.\npub smallest(items) : Vec Int n → Vec Int 3\n  spec\n    requires n ≥ 3\n    ensures length result = 3\n    ensures nondecreasing result\n    ensures smallestOf(result, items)\n  ← ?\n";
    std::fs::write(&file, source).unwrap();
    let uri = format!("file://{}", file.display());
    for lazy in [true, false] {
        let mut c = Client::start("lsp", false);
        let caps = if lazy {
            json!({"textDocument":{"codeAction":{"resolveSupport":{"properties":["edit"]}}}})
        } else {
            json!({})
        };
        let init = c.call("initialize", json!({ "capabilities": caps }));
        assert_eq!(
            init["capabilities"]["codeActionProvider"]["resolveProvider"],
            true
        );
        c.notify("initialized", json!({}));
        c.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":3,"text":source}}),
        );
        c.read();
        let range = json!({"start":{"line":7,"character":4},"end":{"line":7,"character":4}});
        let actions = c.call(
            "textDocument/codeAction",
            json!({"textDocument":{"uri":uri},"range":range,"context":{"diagnostics":[]}}),
        );
        let action = actions
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["title"] == "Synthesize implementation of smallest")
            .unwrap_or_else(|| panic!("{actions}"))
            .clone();
        assert_eq!(action.get("edit").is_none(), lazy, "{action}");
        let action = if lazy {
            c.call("codeAction/resolve", action)
        } else {
            action
        };
        let change = &action["edit"]["documentChanges"][0];
        assert_eq!(change["textDocument"]["version"], 3);
        let edit = &change["edits"][0];
        // Only the `?` is replaced.
        assert_eq!(
            edit["range"]["start"],
            json!({"line":7,"character":4}),
            "{action}"
        );
        assert_eq!(
            edit["range"]["end"],
            json!({"line":7,"character":5}),
            "{action}"
        );
        assert_eq!(edit["newText"], "items → sort → take 3");
        // A stale version is refused instead of applied to changed text.
        if lazy {
            c.notify(
                "textDocument/didChange",
                json!({"textDocument":{"uri":uri,"version":4},
                "contentChanges":[{"text":source.replace("Three", "3")}]}),
            );
            c.read();
            let stale = c.rpc("codeAction/resolve", action.clone());
            assert_eq!(stale["error"]["code"], -32801, "{stale}");
        }
        c.finish();
    }
    // Nothing was written to disk.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
}

#[test]
fn editor_shows_where_calculations_can_fail() {
    let dir = tempfile::tempdir().unwrap();
    let module = dir.path().join("stats.tes");
    let module_src = "use std.array (sum as total)\npub mean(xs) ← total xs ÷ length xs\npub ordered(xs) ← xs → sort\n";
    std::fs::write(&module, module_src).unwrap();
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let program = "mean(xs) ←\n  total ← sum xs\n  total ÷ length xs\n";
    for (uri, text) in [
        ("file:///fail.tes".to_owned(), program),
        (format!("file://{}", module.display()), module_src),
    ] {
        c.notify(
            "textDocument/didOpen",
            json!({"textDocument":{"uri":uri,"version":1,"text":text}}),
        );
        let msg = c.read();
        // Failure sites are hints, not diagnostics. Only the module's public
        // `mean` warns that callers cannot see its nonempty precondition.
        let messages: Vec<&str> = msg["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["message"].as_str().unwrap())
            .collect();
        let expected: &[&str] = if text == module_src {
            &[
                "public mean can fail unless `requires xs nonempty`, which callers cannot see; a spec on this kind of definition would stop its callers from checking, so document it instead",
            ]
        } else {
            &[]
        };
        assert_eq!(messages, expected, "{msg}");
        let hints = c.call(
            "textDocument/inlayHint",
            json!({"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":9,"character":0}}}),
        );
        let fail: Vec<(u64, String)> = hints
            .as_array()
            .unwrap()
            .iter()
            .filter(|h| h["label"].as_str().unwrap().starts_with("can fail"))
            .map(|h| {
                (
                    h["position"]["line"].as_u64().unwrap(),
                    h["label"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let division_line = if text == program { 2 } else { 1 };
        let division = fail.iter().find(|(l, _)| *l == division_line);
        assert!(
            division.is_some_and(|(_, label)| label.contains("division")),
            "{uri}: {hints}"
        );
        // Sorting cannot fail, so its line stays clean.
        assert!(
            fail.iter().all(|(l, _)| *l != 2 || text == program),
            "{hints}"
        );
        let hover = c.call(
            "textDocument/hover",
            json!({"textDocument":{"uri":uri},"position":{"line":division_line,"character":3}}),
        );
        assert!(
            hover["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Can fail on this line:\n  "),
            "{hover}"
        );
    }
    c.finish();
}

#[test]
fn editor_shows_native_tests_as_code_lenses() {
    let source = "pub mean(xs) ← sum xs ÷ length xs\n\ntest \"empty fails\"\n  expectFailure(Precondition, () ↦ mean([]))\n\ntest mean\n  [1]       ⇒ 1\n  [1,2,3]   ⇒ 2\n\nproperty \"prefix is bounded\"\n  for xs : Vec Int n, k : Int\n    requires 0 ≤ k ≤ length xs\n    assert k ≤ n\n";
    let mut c = Client::start("lsp", false);
    let init = c.call("initialize", json!({"capabilities":{}}));
    assert_eq!(
        init["capabilities"]["executeCommandProvider"]["commands"],
        json!(["tessera.showTest"])
    );
    c.notify("initialized", json!({}));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("tests.tes");
    std::fs::write(&file, "").unwrap();
    let uri = format!("file://{}", file.display());
    let source = source.replace(
        "expectFailure(Precondition, () ↦ mean([]))",
        "assert mean([1]) = 1",
    );
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let lenses = c.call("textDocument/codeLens", json!({"textDocument":{"uri":uri}}));
    let titles: Vec<(u64, &str)> = lenses
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["range"]["start"]["line"].as_u64().unwrap(),
                l["command"]["title"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        titles,
        [
            (2, "test \"empty fails\""),
            (5, "2 examples of mean"),
            (6, "row 1"),
            (7, "row 2"),
            (9, "property \"prefix is bounded\" for all xs, k"),
        ],
        "{lenses}"
    );
    let shown = c.call(
        "workspace/executeCommand",
        json!({"command":"tessera.showTest","arguments":lenses[2]["command"]["arguments"]}),
    );
    assert_eq!(
        shown["case"]["row"],
        json!({"kind":"ordinal","value":1}),
        "{shown}"
    );
    assert_eq!(shown["rows"][0]["result"]["status"], "passed", "{shown}");
    assert_eq!(shown["rows"].as_array().unwrap().len(), 1);
    for i in [0, 4] {
        let result = c.call("workspace/executeCommand", lenses[i]["command"].clone());
        let row = &result["rows"][0]["result"];
        assert_eq!(row["status"], "passed", "{result}");
        if i == 4 {
            assert_eq!(row["trials"], json!({"draws":100,"valid":100,"rejected":0}));
            assert!(row.get("input").is_none());
        }
    }
    let mut stale = lenses[2]["command"].clone();
    stale["arguments"][0]["version"] = json!(0);
    assert_eq!(
        c.rpc("workspace/executeCommand", stale)["error"]["code"],
        -32801
    );
    c.finish();
}

#[test]
fn external_test_lens_runs_open_library_and_table_buffers() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("tessera.toml"),
        "[package]\nname = 'stats'\nversion = '1.0.0'\n",
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    let lib = root.join("src/lib.tes");
    let table = root.join("tests/demo.tes");
    fs::write(&lib, "pub total(xs) ← length xs\n").unwrap();
    fs::write(&table, "").unwrap();
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    for (file, source) in [
        (&lib, "pub total(xs) ← sum xs\n"),
        (
            &table,
            "use package (total)\ntest total\n  [3] ⇒ 3\n  \"pair\": [3,4] ⇒ 2\n",
        ),
    ] {
        c.notify("textDocument/didOpen",json!({"textDocument":{"uri":format!("file://{}",file.display()),"version":1,"text":source}}));
        c.read();
    }
    let lenses = c.call(
        "textDocument/codeLens",
        json!({"textDocument":{"uri":format!("file://{}",table.display())}}),
    );
    let table = c.call("workspace/executeCommand", lenses[0]["command"].clone());
    assert_eq!(
        table["message"], "1 passed; 1 failed; 0 unsupported; 0 inconclusive",
        "{table}"
    );
    let row = c.call("workspace/executeCommand", lenses[2]["command"].clone());
    assert_eq!(row["rows"], json!([table["rows"][1]]));
    assert_eq!(row["rows"][0]["line"], 3);
    assert!(
        row["rows"][0]["result"]["detail"]
            .as_str()
            .unwrap()
            .contains("actual 7, expected 2"),
        "{row}"
    );
    c.finish();
}

#[test]
fn editor_serves_semantic_tokens_from_the_scanner_and_resolver() {
    let source = "## Spread.\nuse stats as s\npub spread(xs) : Vec Int n → Int ←\n  μ ← s.mean xs  # \"x\"\n  t ←\n    \"\"\"\n    a#b\n    \"\"\"\n  sum xs - μ + 0x2a\n";
    let mut c = Client::start("lsp", false);
    let init = c.call("initialize", json!({"capabilities":{}}));
    let legend = &init["capabilities"]["semanticTokensProvider"]["legend"];
    let types: Vec<String> = serde_json::from_value(legend["tokenTypes"].clone()).unwrap();
    let mods: Vec<String> = serde_json::from_value(legend["tokenModifiers"].clone()).unwrap();
    c.notify("initialized", json!({}));
    let uri = "file:///semantic.tes";
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let data = c.call(
        "textDocument/semanticTokens/full",
        json!({"textDocument":{"uri":uri}}),
    )["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as usize)
        .collect::<Vec<_>>();
    let lines: Vec<&str> = source.lines().collect();
    let (mut line, mut start) = (0, 0);
    let mut seen = vec![];
    for t in data.chunks(5) {
        if t[0] > 0 {
            start = 0;
        }
        line += t[0];
        start += t[1];
        let text: String = lines[line]
            .encode_utf16()
            .skip(start)
            .take(t[2])
            .map(|u| u as u8 as char)
            .collect();
        let names: Vec<&str> = mods
            .iter()
            .enumerate()
            .filter(|(i, _)| t[4] & (1 << i) != 0)
            .map(|(_, m)| m.as_str())
            .collect();
        seen.push((line, text, types[t[3]].clone(), names.join(",")));
    }
    let has = |line: usize, text: &str, ty: &str, mods: &str| {
        assert!(
            seen.iter()
                .any(|s| s.0 == line && s.1 == text && s.2 == ty && s.3 == mods),
            "{line} {text} {ty} {mods}: {seen:#?}"
        );
    };
    has(0, "## Spread.", "comment", "documentation");
    has(1, "use", "keyword", "");
    has(1, "s", "namespace", "declaration");
    has(2, "spread", "function", "declaration,public");
    has(2, "xs", "parameter", "declaration");
    has(2, "n", "typeParameter", "declaration");
    has(2, "Vec", "type", "defaultLibrary");
    has(3, "s", "namespace", "");
    has(3, "mean", "property", "");
    has(3, "# \"x\"", "comment", "");
    // A text block is one token per line, and `#` inside it is text.
    has(5, "\"\"\"", "string", "");
    has(6, "    a#b", "string", "");
    has(7, "    \"\"\"", "string", "");
    has(8, "sum", "function", "defaultLibrary");
    has(8, "0x2a", "number", "");
    // UTF-16 columns: μ is one unit.
    let mu = data
        .chunks(5)
        .filter(|t| t[3] == types.iter().position(|t| t == "variable").unwrap());
    assert_eq!(mu.count(), 3, "{seen:#?}");
    let after = seen.iter().find(|s| s.0 == 8 && s.1 == "+").unwrap();
    assert_eq!(after.2, "operator");
    c.finish();
}

#[test]
fn editor_checks_untyped_helpers_at_their_calls() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    let uri = format!("file://{}", file.display());
    let used = "twice(f, x) ← f(f(x))\n\nmain(x) : Int → Int ← twice(n ↦ n + 1, x)\n";
    std::fs::write(&file, used).unwrap();
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":used}}),
    );
    assert_eq!(c.read()["params"]["diagnostics"], json!([]));
    let unused = "twice(f, x) ← f(f(x))\n\nmain(x) : Int → Int ← x + 1\n";
    c.notify(
        "textDocument/didChange",
        json!({"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":unused}]}),
    );
    let found = c.read()["params"]["diagnostics"].clone();
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found[0]["severity"], 3, "{found}");
    assert_eq!(found[0]["range"]["start"]["line"], 0, "{found}");
    assert!(
        found[0]["message"]
            .as_str()
            .unwrap()
            .contains("twice was not checked"),
        "{found}"
    );
    c.finish();
}

#[test]
fn editor_fills_a_hole_that_returns_a_bare_number() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("average.tes");
    let source = "pub average(xs) : Vec Int n → F64\n  spec\n    requires n ≥ 1\n    ensures result mean-of xs\n  ← ?\n";
    std::fs::write(&file, source).unwrap();
    let uri = format!("file://{}", file.display());
    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":uri,"version":1,"text":source}}),
    );
    c.read();
    let actions = c.call(
        "textDocument/codeAction",
        json!({"textDocument":{"uri":uri},"range":{"start":{"line":4,"character":4},"end":{"line":4,"character":4}},"context":{"diagnostics":[]}}),
    );
    let edit = &actions[0]["edit"]["documentChanges"][0]["edits"][0];
    assert_eq!(edit["newText"], "sum xs ÷ length xs", "{actions}");
    c.finish();
}

#[test]
fn editor_reports_the_same_contract_findings_as_check() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("contracts.tes");
    let source = "pub good(n) : Int → Int\n  spec\n    ensures result = n\n  ← n\n\npub bad(n) : Int → Int\n  spec\n    ensures result = n\n  ← n + 1\n\npub worse(n) : Int → Result Int String\n  spec\n    ensures not isOk(result)\n  ← Ok(n)\n";
    std::fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--no-lean"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let checked = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();

    let mut c = Client::start("lsp", false);
    c.call("initialize", json!({"capabilities":{}}));
    c.notify("initialized", json!({}));
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":format!("file://{}", file.display()),"version":1,"text":source}}),
    );
    let message = c.read();
    let issues = message["params"]["diagnostics"].as_array().unwrap();
    let found = issues
        .iter()
        .map(|issue| {
            (
                issue["severity"].as_u64().unwrap(),
                issue["range"]["start"]["line"].as_u64().unwrap(),
                issue["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        found.iter().map(|f| (f.0, f.1)).collect::<Vec<_>>(),
        [(3, 0), (1, 7), (1, 12)],
        "{message}"
    );
    for ((_, _, text), name) in found.iter().zip(["good", "bad", "worse"]) {
        let finding = &text[text.find(name).unwrap()..];
        assert!(checked.contains(finding), "{finding}\n{checked}");
    }

    // A buffer without a file reports the counterexample too.
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument":{"uri":"untitled:one","version":1,"text":source}}),
    );
    let message = c.read();
    let issue = &message["params"]["diagnostics"][0];
    assert_eq!(issue["severity"], 1, "{message}");
    assert_eq!(issue["range"]["start"]["line"], 7, "{message}");
    c.finish();
}
