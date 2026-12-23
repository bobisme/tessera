//! I/O errors that pass between packaged tasks, against the interpreter.
use super::{task_effects::*, *};

const SOURCE: &str = "tests/fixtures/tasks/native-errors.tes";

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE)
}

/// Grants for `data` and an absent key; `other` exists without a grant.
struct Files(String);

impl Files {
    fn new(root: &Path) -> Self {
        let files = root.join("error-files");
        fs::create_dir(&files).unwrap();
        fs::write(files.join("data"), "hello\n").unwrap();
        fs::write(files.join("other"), "not granted").unwrap();
        Self(format!("--fs-root={}", files.display()))
    }

    /// The output of `entry` for each input.
    fn outputs(&self, app: &Path, source: &Path, entry: &str, inputs: &[i32]) -> Vec<Output> {
        let flags = ["--stdout", &self.0, "--read=data", "--read=absent"];
        let run = |k: &i32| compare(app, source, &["--only", entry], &flags, &k.to_string());
        inputs.iter().map(run).collect()
    }
}

fn built(
    root: &Path,
    source: &Path,
    entry: &str,
    build: impl Fn(&Path, &Path) -> Command,
) -> PathBuf {
    let app = root.join(format!("errors-{entry}"));
    let output = build(source, &app)
        .args(["--only", entry, "--native-effects"])
        .output()
        .unwrap();
    success(&output);
    app
}

/// Each shape is captured, sent and returned by the same task.
pub(super) fn shapes(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let files = Files::new(root);
    let tested = [
        ("plain", "Ok(\"Denied Denied\")"),
        ("results", "\"err LimitExceeded, err LimitExceeded\""),
        ("options", "Ok(\"some Denied, some Denied\")"),
        ("pairs", "Ok(\"0 Denied 0 Denied\")"),
        ("records", "Ok(\"n0 Denied n0 Denied\")"),
        ("sets", "\"read Denied, read Denied\""),
    ];
    for (entry, first) in tested {
        let app = built(root, &source(), entry, &build);
        // Of the entries that can fail, only `main` would report it (bn-3h4r).
        let inputs = if first.starts_with("Ok") {
            &[0, 1, 2][..]
        } else {
            &[0, 1, 2, 3, 4, 9, -1]
        };
        let outputs = files.outputs(&app, &source(), entry, inputs);
        assert_eq!(text(&outputs[0]), format!("⟨result: {first}⟩\n"));
    }
    let app = built(root, &source(), "printed", &build);
    let outputs = files.outputs(&app, &source(), "printed", &[0, 1]);
    assert_eq!(text(&outputs[0]), "printed\n⟨result: \"ok\"⟩\n");
    assert_eq!(text(&outputs[1]), "⟨result: \"Denied\"⟩\n");
}

/// Equality, and errors whose task has ended, was cancelled or has a failing
/// peer.
pub(super) fn lifetimes(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let files = Files::new(root);
    let run = |entry: &str| {
        let app = built(root, &source(), entry, &build);
        files.outputs(&app, &source(), entry, &[0, 1, 2])
    };
    // Different places, and the same error or another one.
    let equal = run("equal");
    assert_eq!(text(&equal[0]), "⟨result: (true, true, true)⟩\n");
    assert_eq!(text(&equal[1]), "⟨result: (false, true, false)⟩\n");

    let waited = run("waited");
    let cancelled = "⟨result: Ok((\"some Denied\", \"no error\", \"no error\"))⟩\n";
    assert_eq!(text(&waited[0]), cancelled);
    assert_eq!(failure(&waited[1])["class"], "arithmetic");
    assert!(text(&waited[2]).starts_with("sent both\n"));

    let shared = run("shared");
    assert_eq!(
        text(&shared[2]),
        "⟨result: Ok((\"none\", \"NotFound Denied\", \"some Denied\", \"NotFound\"))⟩\n"
    );
}

/// The entry returns an error of a task that has ended.
pub(super) fn reports(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let files = Files::new(root);
    let app = built(root, &source(), "main", &build);
    // From a child, a grandchild, a channel, a child without the right, and
    // no error.
    let outputs = files.outputs(&app, &source(), "main", &[0, 1, 2, 3, 9]);
    for (output, error) in outputs
        .iter()
        .zip(["Denied", "Denied", "NotFound", "Denied"])
    {
        let message = format!("entry returned Err({error})");
        assert_eq!(failure(output)["message"], message);
    }
    success(&outputs[4]);

    // Only the entry `main` reports the error it returns (bn-3h4r). In an
    // error set the report also names the read that failed, in the task.
    let program = fs::read_to_string(source()).unwrap();
    let program = program
        .replace("pub main(k)", "pub other(k)")
        .replace("pub wrapped(k)", "pub main(k)");
    let read = program
        .lines()
        .position(|line| line.contains("tryReadBytes(key"));
    let read = read.unwrap() + 1;
    let wrapped = root.join("wrapped.tes");
    fs::write(&wrapped, program).unwrap();
    fs::remove_file(app).unwrap();
    let app = built(root, &wrapped, "main", &build);
    let outputs = files.outputs(&app, &wrapped, "main", &[0, 1, 2, 3, 4]);
    for output in &outputs[..2] {
        let failure = failure(output);
        assert_eq!(failure["class"], "returned_error");
        assert_eq!(failure["related"][0]["line"], read, "{failure}");
    }
    // Two errors name no single place, and the other alternative has none.
    for output in &outputs[2..4] {
        assert!(failure(output)["related"].is_null());
    }
    success(&outputs[4]);
}

/// An error may cross on its own, but no collection holds one. Here a task
/// captures the fields that are also an item of a sequence. The one use is
/// admitted and the other refused, whichever comes first.
pub(super) fn refused(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const COLLECTION: &str = "native collections cannot hold Bytes, IOError or streams";
    const CROSSING: &str = "Bytes and streams cannot pass between native tasks";
    const HEAD: &str = r#"use std.task as task
use std.fs as fs

pair(k) : Int → Result (Int, IOError) Int ←
  match fs.tryReadBytes("a", k)
    Ok(_) → Err(k)
    Err(e) → Ok((k, e))

cross(n, e, unit) ← task.join(task.spawn(unit ↦ (n, e), []))

listed(p) : (Int, IOError) → Seq (Int, IOError) ← [p]

"#;
    let crossing = "  a ← task.scope(cross(k, p.1))\n";
    let listing = "  same ← listed(p) = listed((k, p.1))\n";
    let both = |first: &str, second: &str| {
        format!(
            "{HEAD}main(k) : Int → Result (Option (Int, IOError), Bool) Int ←\n  p ← pair(k)?\n{first}{second}  Ok((a, same))\n"
        )
    };
    let entry = |body: &str, result: &str| {
        format!(
            "{HEAD}{body}\nmain(k) : Int → Result ({result}) Int ←\n  p ← pair(k)?\n  Ok(task.scope(run(p)))\n"
        )
    };
    let app = root.join("refused-error");
    let refusal = |text: &str| {
        let source = root.join("refused-error.tes");
        fs::write(&source, text).unwrap();
        let output = build(&source, &app)
            .args(["--native-effects", "--json"])
            .output()
            .unwrap();
        assert!(!app.exists(), "{text}");
        let failure = failure(&output);
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert!(failure["declaration"]["line"].is_u64(), "{failure}");
        failure["message"].as_str().unwrap().to_owned()
    };
    for (text, why) in [
        (both(crossing, listing), COLLECTION),
        (both(listing, crossing), COLLECTION),
        // A collection inside a message is a collection.
        (
            entry(
                "run(p, unit) ← task.join(task.spawn(unit ↦ listed(p), []))\n",
                "Option (Seq (Int, IOError))",
            ),
            COLLECTION,
        ),
        // `map` collects the results.
        (
            entry(
                "one(p, x, unit) ← p\n\nrun(p, unit) ←\n  tickets ← map(x ↦ task.spawn(one(p, x), []), [1, 2])\n  map(h ↦ task.join(h), tickets)\n",
                "Seq (Option (Int, IOError))",
            ),
            COLLECTION,
        ),
        (
            entry(
                "run(p, unit) ← task.join(task.spawn(unit ↦ (p, encodeUtf8(\"x\")), []))\n",
                "Option ((Int, IOError), Bytes)",
            ),
            CROSSING,
        ),
    ] {
        let message = refusal(&text);
        assert!(message.contains(why), "{message}\n{text}");
    }
    // Without the comparison of collections it builds.
    let text = both(crossing, "  same ← true\n");
    let source = root.join("admitted-error.tes");
    fs::write(&source, text).unwrap();
    let output = build(&source, &app)
        .arg("--native-effects")
        .output()
        .unwrap();
    success(&output);
}
