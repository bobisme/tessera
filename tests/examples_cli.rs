//! `run --text` and `test --examples`.
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const ROOMS: &str = r#"use std.io as io
use std.text as text

type Shape ← Dot | Line(Int)

row(line: String) → Result String String ←
  match text.words(line)
    [room, hours] → Ok(f"{text.padEnd(room, 7, ' ')}{text.padStart(hours, 3, ' ')}")
    _ → Err(f"expected a room and hours, got \"{line}\"")

main(input: String) → Result String String ←
  rows ← tryFold((done, line) ↦ Ok([..done, row(line)?]), [], text.lines(input))?
  Ok(text.joinWith("\n", rows))

echo(s: String) → String ← s
noted(s: String) → String ← match io.printError("note")
  Ok(_) → s
  Err(_) → "no note"
counts(words: Seq String, k: Int) → Map String Int ← mapFromEntries([("n", length(words)), ("k", quotient(10, k))])
mean(a: Vec F64 n) → F64 ← sum(a)
twice(a: Vec Int n) → Vec Int n ← map(x ↦ x × 2, a)
half(n: Int) → ⟨half: Int ∥ rest: (Int, Bool)⟩ ← ⟨half: quotient(n, 2) ∥ rest: (n, n > 2)⟩
shape(n: Int) → Shape ← Line(n)
three() → Int ← 3
loose(a) ← sum a

test echo
  "a" ⇒ "a"
"#;

fn folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("rooms.tes"), ROOMS).unwrap();
    dir
}

fn call(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|scope| {
        // A refused program does not read its input.
        scope.spawn(move || {
            let _ = stdin.write_all(input);
        });
        child.wait_with_output().unwrap()
    })
}

fn text(only: &str, input: &[u8]) -> Output {
    let args = ["run", "rooms.tes", "--only", only, "--text"];
    call(folder().path(), &args, input)
}

/// Standard output of a refused command must be empty.
fn refusal(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn text_goes_in_and_out_without_change() {
    let large = "héllo\twörld\r\n".repeat(200_000);
    for input in ["", "\n", "a", "a\n", "a\r\nb", "\u{feff}é\0\n\n", &large] {
        let output = text("echo", input.as_bytes());
        assert!(output.status.success(), "{:?}", output.stderr);
        assert!(output.stdout == input.as_bytes(), "{} bytes", input.len());
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn text_reads_a_file_and_takes_the_flag_anywhere() {
    let dir = folder();
    fs::write(dir.path().join("in.txt"), "hall 3\nattic 12\n").unwrap();
    for args in [
        &["run", "rooms.tes", "in.txt", "--text"][..],
        &["run", "rooms.tes", "--text", "in.txt"],
        &["run", "--text", "rooms.tes", "in.txt", "--json"],
        &["run", "rooms.tes", "in.txt", "--text", "--no-data-opt"],
        &["run", "rooms.tes", "in.txt", "--text", "--strict-opt"],
    ] {
        let output = call(dir.path(), args, b"");
        assert!(output.status.success(), "{args:?} {output:?}");
        assert_eq!(output.stdout, b"hall     3\nattic   12", "{args:?}");
    }
    let output = call(dir.path(), &["run", "rooms.tes", "--text", "-"], b"hall 3");
    assert_eq!(output.stdout, b"hall     3");
    let output = call(dir.path(), &["run", "rooms.tes", "no.txt", "--text"], b"");
    assert!(refusal(&output).contains("no.txt"));
}

#[test]
fn a_returned_err_and_invalid_utf8_print_no_text() {
    let error = refusal(&text("main", b"hall"));
    assert!(error.contains("expected a room and hours"), "{error}");
    let args = ["run", "rooms.tes", "--text", "--json"];
    let error = refusal(&call(folder().path(), &args, b"hall"));
    let error: serde_json::Value = serde_json::from_str(&error).unwrap();
    assert_eq!(error["class"], "returned_error");
    let error = refusal(&text("echo", b"a\xff"));
    assert!(error.contains("valid UTF-8"), "{error}");
}

#[test]
fn text_refuses_other_signatures_and_names_the_type() {
    for (only, found) in [
        (
            "counts",
            "counts has the type (Seq String, Int) → Map String Int",
        ),
        ("mean", "mean has the type Vec F64 n → F64"),
        ("half", "half has the type (Int) → ⟨half: Int"),
        ("shape", "shape has the type (Int) → Shape@"),
        ("three", "three has the type () → Int"),
        ("loose", "loose states no types"),
    ] {
        let error = refusal(&text(only, b"x"));
        let needs = "--text needs an entry with one String parameter that returns String or Result String e; ";
        assert!(error.contains(&format!("{needs}{found}")), "{error}");
    }
}

#[test]
fn text_with_other_flags() {
    for (args, why) in [
        (
            &["run", "rooms.tes", "--text", "--stdout"][..],
            "leave out --stdout",
        ),
        (&["run", "rooms.tes", "--text", "--args"], "--args requires"),
        (
            &["run", "rooms.tes", "--text", "--text"],
            "duplicate flag --text",
        ),
        (
            &["run", "rooms.tes", "--text", "--dims", "n=2"],
            "--dims is for arrays",
        ),
        (&["inspect", "rooms.tes", "--text"], "--text is for run"),
        (&["run", "rooms.tes", "--text", "--only", "noted"], "stderr"),
    ] {
        let error = refusal(&call(folder().path(), args, b"a"));
        assert!(error.contains(why), "{args:?} {error}");
    }
    let args = ["run", "rooms.tes", "--text", "--only", "noted", "--stderr"];
    let output = call(folder().path(), &args, b"a");
    assert_eq!(
        (&output.stdout[..], &output.stderr[..]),
        (&b"a"[..], &b"note\n"[..])
    );
}

fn examples(only: &str, examples: &str, json: bool) -> (Option<i32>, String, String) {
    let mut args = vec!["test", "rooms.tes", "--examples", "-", "--only", only];
    args.extend(json.then_some("--json"));
    let output = call(folder().path(), &args, examples.as_bytes());
    let [out, err] = [output.stdout, output.stderr].map(|text| String::from_utf8(text).unwrap());
    (output.status.code(), out, err)
}

const MIXED: &str = r#"[
  {"input": "hall 3\n", "output": "hall     3"},
  {"name": "three rooms", "input": "hall 3\nattic 12\ncellar 4", "output": "hall     3\nattic   13\ncellar   4"},
  {"input": "hall 3", "output": "hall     3\n"},
  {"name": "no hours", "input": "hall", "output": "hall"},
  {"input": "hall", "output": {"err": "expected a room and hours, got \"hall\""}},
  {"input": 3, "output": "x"},
  {"input": "hall 3", "output": 3}
]"#;

#[test]
fn every_example_runs_and_failures_show_the_difference() {
    let (status, out, err) = examples("main", MIXED, false);
    assert_eq!((status, err.as_str()), (Some(1), ""));
    let expected = "FAIL example 2 \"three rooms\"
  line 2 differs:
             1 | hall     3
    expected 2 | attic   13
    got      2 | attic   12
             3 | cellar   4
FAIL example 3
  only the end differs: expected one newline there, got no newline
FAIL example 4 \"no hours\"
  returned Err(\"expected a room and hours, got \\\"hall\\\"\")
FAIL example 6
  rooms.tes:11: argument 1: expected String
FAIL example 7
  output: expected String
examples of main: 2 passed; 5 failed; test blocks not run: 1
";
    // The place of a failure has the full path of the file.
    let out: String = out
        .lines()
        .map(|line| match line.split_once("rooms.tes:") {
            Some((_, rest)) => format!("  rooms.tes:{rest}\n"),
            None => format!("{line}\n"),
        })
        .collect();
    assert_eq!(out, expected);
}

#[test]
fn examples_as_json_give_the_same() {
    let (status, out, _) = examples("main", MIXED, true);
    assert_eq!(status, Some(1));
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["function"], "main");
    assert_eq!(report["passed"], 2);
    assert_eq!(report["failed"], 5);
    assert_eq!(report["tests_not_run"], 1);
    let failures = report["failures"].as_array().unwrap();
    let reasons: Vec<_> = failures
        .iter()
        .map(|f| f["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        ["text", "final_newline", "failure", "failure", "example"]
    );
    assert_eq!(failures[0]["name"], "three rooms");
    assert_eq!(failures[0]["example"], 2);
    assert_eq!(failures[0]["line"], 2);
    assert_eq!(failures[0]["lines"][1]["text"], "attic   13");
    let (status, out, _) = examples("echo", r#"[{"input":"","output":""}]"#, true);
    assert!(
        status == Some(0) && out.contains("\"failures\": []"),
        "{out}"
    );
}

#[test]
fn examples_call_functions_of_other_types() {
    for (only, list, passed, shown) in [
        (
            "counts",
            r#"[{"input":[["a","b"],2],"output":[["k",5],["n",2]]},
                {"input":[["a"],0],"output":[]},
                {"input":[[],2],"output":[["n",0],["k",4]]},
                {"input":3,"output":[]}, {"input":[[]],"output":[]}]"#,
            1,
            &[
                "division by zero",
                "expected [[\"k\",4],[\"n\",0]]\n  got      [[\"k\",5],[\"n\",0]]",
                "input must be the list of arguments",
                "expected 2 scalar arguments, got 1",
            ][..],
        ),
        // One parameter takes the input itself, also if that is a list.
        (
            "mean",
            r#"[{"input":[0.1,0.2],"output":0.30000000000000004},{"input":[1,2],"output":4}]"#,
            1,
            &["got      3.0"],
        ),
        (
            "half",
            r#"[{"input":5,"output":{"half":2,"rest":[5,true]}},{"input":5,"output":{"half":2,"rest":[5,false]}}]"#,
            1,
            &["got      {\"half\":2,\"rest\":[5,true]}"],
        ),
        ("three", r#"[{"input":[],"output":3}]"#, 1, &[]),
        (
            "echo",
            r#"[{"input":"a\r\n","output":"a\n"}]"#,
            0,
            &["only line endings differ, first in line 1: got \\r\\n, expected \\n"],
        ),
    ] {
        let (_, out, err) = examples(only, list, false);
        let count = format!("examples of {only}: {passed} passed");
        assert!(out.contains(&count), "{out}{err}");
        for part in shown {
            assert!(out.contains(part), "{part}\n{out}");
        }
    }
}

#[test]
fn examples_refuse_what_they_cannot_run() {
    let one = r#"[{"input":1,"output":1}]"#;
    for (only, list, why) in [
        ("shape", one, "an example cannot give a Shape@"),
        ("loose", one, "needs the types"),
        ("twice", one, "only the evaluator for arrays runs it"),
        ("noted", one, "stderr"),
        ("nothing", one, "no local definition 'nothing'"),
        ("echo", "[]", "the list has no examples"),
        ("echo", "{", "expected a JSON list"),
        ("echo", "[1]", "example 1 is not an object"),
        (
            "echo",
            r#"[{"input":"a","expected":"a"}]"#,
            "example 1 has no \"output\"; unknown: \"expected\"",
        ),
        (
            "echo",
            r#"[{"name":1,"input":"a","output":"a"}]"#,
            "the name of example 1 is not a text",
        ),
    ] {
        let (status, out, err) = examples(only, list, false);
        assert_eq!((status, out.as_str()), (Some(1), ""), "{only} {list}");
        assert!(err.contains(why), "{only}: {err}");
    }
    // Other fields are ignored in a complete example.
    let list = r#"[{"input":"a","output":"a","note":1}]"#;
    assert_eq!(examples("echo", list, false).0, Some(0));
    let args = ["test", "rooms.tes", "--examples"];
    let error = refusal(&call(folder().path(), &args, b""));
    assert!(error.contains("after --examples"), "{error}");
}

#[test]
fn many_examples_compile_once_and_list_the_failures_after_the_first() {
    let list: Vec<_> = (0..1000)
        .map(|i| serde_json::json!({"input": format!("{i}"), "output": format!("{}", i.max(500))}))
        .collect();
    let list = serde_json::to_string(&list).unwrap();
    let (_, out, _) = examples("echo", &list, false);
    let rest = "FAIL 480 more examples (--json shows all): 21 to 500\n";
    assert!(out.contains(rest), "{out}");
    assert!(out.contains("examples of echo: 500 passed; 500 failed"));
}

// util-linux script gives the child a terminal.
#[cfg(target_os = "linux")]
#[test]
fn a_terminal_changes_neither_output() {
    let dir = folder();
    fs::write(dir.path().join("in.txt"), "hall 3\nattic 12").unwrap();
    let list = r#"[{"input":"a","output":"b"}]"#;
    fs::write(dir.path().join("e.json"), list).unwrap();
    for (args, expected) in [
        ("run rooms.tes in.txt --text", "hall     3\nattic   12"),
        (
            "test rooms.tes --only echo --examples e.json",
            "FAIL example 1\n  line 1 differs:\n    expected 1 | b\n    got      1 | a\nexamples of echo: 0 passed; 1 failed; test blocks not run: 1\n",
        ),
    ] {
        let output = Command::new("script")
            .current_dir(dir.path())
            .env("TESSERA_BIN", env!("CARGO_BIN_EXE_tessera"))
            .env("TERM", "xterm")
            .env("SHELL", "/bin/sh")
            .args(["-qec", &format!("\"$TESSERA_BIN\" {args}"), "/dev/null"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(text, expected);
    }
}
