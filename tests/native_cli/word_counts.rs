//! Packaged word counts over a file stream, against the interpreter and stock
//! Rust.
use super::{
    task_effects::{checked_heap, failure, limited, text},
    *,
};
use serde_json::{Value, json};
use std::ffi::OsString;

const SOURCE: &str = "tests/fixtures/tasks/native-word-counts.tes";
const EXAMPLE: &str = "examples/std-word-count-stream.tes";
const ROOMY: [i64; 3] = [1 << 40, 100, 1 << 40];

struct Counts {
    root: PathBuf,
}

struct App {
    /// The interpreter first, then the packaged program and any stock build.
    programs: Vec<Vec<OsString>>,
}

impl Counts {
    fn new(root: &Path) -> Self {
        let root = root.join("counts");
        fs::create_dir_all(root.join("files/dir")).unwrap();
        Self { root }
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) {
        fs::write(self.root.join("files").join(name), contents).unwrap();
    }

    fn command(
        &self,
        source: &str,
        entry: &str,
        build: impl Fn(&Path, &Path) -> Command,
    ) -> Command {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(source);
        let mut command = build(&source, &self.root.join(entry));
        command.args(["--only", entry]);
        command
    }

    fn built(
        &self,
        source: &str,
        entry: &str,
        stock: bool,
        build: impl Fn(&Path, &Path) -> Command,
    ) -> App {
        let mut command = self.command(source, entry, build);
        success(&command.arg("--native-effects").output().unwrap());
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(source);
        let reference = [TESSERA.into(), "run".into(), path.clone().into()];
        let only = ["--only".into(), entry.into()];
        let mut programs = vec![
            reference.into_iter().chain(only).collect(),
            vec![self.root.join(entry).into()],
        ];
        if stock {
            let app = self.root.join(format!("{entry}-stock"));
            let mut command = Command::new(TESSERA);
            command
                .args(["build", "--backend", "rust"])
                .arg(&path)
                .args(["--only", entry]);
            success(&command.arg("-o").arg(&app).output().unwrap());
            programs.push(vec![app.into()]);
        }
        App { programs }
    }

    /// Run every program and return what the packaged one did.
    fn compare(&self, app: &App, grants: &[&str], words: &[&str], input: &str) -> Output {
        let outputs = app.programs.iter().enumerate().map(|(index, program)| {
            let mut command = limited(Path::new(&program[0]));
            if index == 1 {
                checked_heap(command.env_clear());
            }
            command.args(&program[1..]).args(["--stdout", "--json"]);
            command.arg(self.files()).args(grants);
            if !words.is_empty() {
                command.args(["--args", "--"]).args(words);
            }
            call(&mut command, Path::new(""), input)
        });
        let mut outputs: Vec<_> = outputs.collect();
        for (at, other) in outputs.iter().enumerate().skip(1) {
            // Stock orders the fields of a report differently.
            let parsed = |output: &Output| serde_json::from_slice::<Value>(&output.stderr).ok();
            assert_eq!(other.status, outputs[0].status, "{at} {input}");
            assert_eq!(other.stdout, outputs[0].stdout, "{at} {input}");
            assert_eq!(parsed(other), parsed(&outputs[0]), "{at} {input}");
        }
        assert_eq!(outputs[1].stderr, outputs[0].stderr);
        outputs.swap_remove(1)
    }

    fn files(&self) -> OsString {
        let mut flag = OsString::from("--fs-root=");
        flag.push(self.root.join("files"));
        flag
    }

    fn count(&self, app: &App, size: i64, limits: [i64; 3]) -> Output {
        self.compare(
            app,
            &["--read=data"],
            &[],
            &json!(["data", size, limits]).to_string(),
        )
    }
}

/// What a finished count printed, without the frame of the result.
fn shown(output: &Output) -> &str {
    let shown = text(output).strip_prefix("before\n⟨result: Ok(");
    shown
        .and_then(|rest| rest.strip_suffix(")⟩\n"))
        .expect(text(output))
}

/// Characters split between chunks, contextual lowercase and every limit.
pub(super) fn limits(root: &Path, stock: bool, build: impl Fn(&Path, &Path) -> Command) {
    let counts = Counts::new(root);
    let app = counts.built(SOURCE, "entries", stock, build);
    let long = "too long";
    let many = "too many";
    for (contents, [bytes, word, keys], expected) in [
        ("Β β A", [7, 1, 2], r#"Ok([("β", 2), ("a", 1)])"#),
        ("b!\u{2003}ΟΣ\nΟΣΑ ΟΣ’\t😀", [99, 4, 9], {
            r#"Ok([("b!", 1), ("ος", 1), ("οσα", 1), ("ος’", 1), ("😀", 1)])"#
        }),
        ("", [0, 0, 0], "Ok([])"),
        (" \n\u{a0}", [4, 0, 0], "Ok([])"),
        ("abc", [3, 3, 1], r#"Ok([("abc", 1)])"#),
        ("abc", [3, 2, 1], long),
        ("abc", [3, 3, 0], many),
        // Lowercase makes this one longer, so 2 characters do not fit in 3.
        ("İİ", [99, 4, 9], "Ok([(\"i\\u{307}i\\u{307}\", 1)])"),
        ("İİ", [99, 3, 9], long),
        ("a b a b", [99, 1, 2], r#"Ok([("a", 2), ("b", 2)])"#),
        ("a b a c", [99, 1, 2], many),
        // The first limit that a word exceeds.
        ("a b cc", [99, 1, 1], many),
        ("a bb c", [99, 1, 1], long),
    ] {
        counts.write("data", contents);
        for size in [1, 2, 3, 64] {
            let output = counts.count(&app, size, [bytes, word, keys]);
            let expected = match expected {
                limit if limit == long || limit == many => format!("Err(\"{limit}\")"),
                table => table.to_owned(),
            };
            assert_eq!(shown(&output), expected, "{contents:?} by {size}");
        }
    }
    // Malformed text and the size limit fail also after a word was too long.
    for (contents, [bytes, word, keys], error) in [
        (&b"\xff"[..], [9, 9, 9], "InvalidUtf8(byteOffset: 0)"),
        (b"ab \xe2\x28\xa1", [9, 9, 9], "InvalidUtf8(byteOffset: 3)"),
        (b"abc \xed\xa0\x80", [9, 1, 9], "InvalidUtf8(byteOffset: 4)"),
        (b"a \xf0\x9f\x98", [9, 9, 9], "InvalidUtf8(byteOffset: 2)"),
        (b"a \xf0\x9f\x98", [5, 9, 0], "InvalidUtf8(byteOffset: 2)"),
        (b"a \xf0\x9f\x98", [4, 9, 9], "LimitExceeded"),
        (b"abc", [2, 1, 9], "LimitExceeded"),
        (b"abc\xff", [2, 9, 9], "LimitExceeded"),
        (b"a", [0, 9, 9], "LimitExceeded"),
    ] {
        counts.write("data", contents);
        for size in [1, 2, 3, 64] {
            let output = counts.count(&app, size, [bytes, word, keys]);
            let failed = failure(&output);
            let message = format!("unicodeWordFrequencies: {error}");
            assert_eq!(failed["message"], message, "{contents:?} by {size}");
            assert_eq!(failed["operation"], "unicodeWordFrequencies");
        }
    }
}

/// Checks before the first read, grants, and owners of the counts.
pub(super) fn grants(root: &Path, stock: bool, build: impl Fn(&Path, &Path) -> Command) {
    let counts = Counts::new(root);
    counts.write("data", "b a b c");
    let app = counts.built(SOURCE, "entries", stock, &build);
    // The limits are checked before the file is opened.
    for grants in [&["--read=data"][..], &[]] {
        for limits in [[-1, 9, 9], [9, -1, 9], [9, 9, i64::MIN]] {
            let input = json!(["data", 2, limits]).to_string();
            let output = counts.compare(&app, grants, &[], &input);
            let failed = failure(&output);
            assert_eq!(failed["class"], "precondition");
            let message = "word frequency limits must be nonnegative and in range";
            assert_eq!(failed["message"], message);
            assert_eq!(text(&output), "before\n");
        }
    }
    let output = counts.count(&app, 0, [9; 3]);
    assert_eq!(failure(&output)["operation"], "streamFile");
    let every = ["--read=data", "--read=absent", "--read=dir"];
    for (name, error) in [
        ("absent", "NotFound"),
        ("dir", "Denied"),
        ("other", "Denied"),
    ] {
        let input = json!([name, 2, [9, 9, 9]]).to_string();
        let output = counts.compare(&app, &every, &[], &input);
        let message = format!("streamFile.acquire: {error}");
        assert_eq!(failure(&output)["message"], message);
    }

    let kept = counts.built(SOURCE, "kept", stock, &build);
    for (keys, divisor, expected) in [
        (3, 2, r#"(9, [("b", 2), ("a", 1), ("c", 1)])"#),
        (2, 2, r#"(6, [("too many", 1), ("none", 1)])"#),
    ] {
        let input = json!(["data", keys, divisor]).to_string();
        let output = counts.compare(&kept, &every, &[], &input);
        assert_eq!(text(&output), format!("⟨result: Ok({expected})⟩\n"));
        let input = json!(["data", keys, 0]).to_string();
        let output = counts.compare(&kept, &every, &[], &input);
        assert_eq!(failure(&output)["class"], "arithmetic");
    }

    let used = counts.built(SOURCE, "used", stock, &build);
    for (contents, key, expected) in [
        ("b a b c", "b", Some("(3, 7, 2, true)")),
        ("b a b c", "c", Some("(3, 7, 1, true)")),
        ("a b a c", "a", Some("(3, 7, 2, false)")),
        ("b a b", "a", Some("(2, 7, 1, false)")),
        ("b a b", "c", None),
        ("", "c", None),
    ] {
        counts.write("data", contents);
        let input = json!(["data", key]).to_string();
        let output = counts.compare(&used, &every, &[], &input);
        match expected {
            Some(shown) => assert_eq!(text(&output), format!("⟨result: Ok({shown})⟩\n")),
            None => assert_eq!(failure(&output)["operation"], "mapGet"),
        }
    }

    // A stream in each turn. The last turn has the limit of the input.
    let looped = counts.built(SOURCE, "looped", stock, &build);
    counts.write("data", "b a b c");
    for limit in ["[1]", "[3]", "[2]", "[0]"] {
        counts.compare(&looped, &every, &[], limit);
    }

    // Streams beside tasks wait for bn-2pwjv.
    let mut command = counts.command(SOURCE, "tasked", &build);
    let output = command.args(["--native-effects", "--json"]).output();
    let failed = failure(&output.unwrap());
    assert_eq!(failed["class"], "unsupported_target", "{failed}");
    assert_eq!(failed["operation"], "streamFile", "{failed}");
    assert!(!counts.root.join("tasked").exists());
}

/// The example program, whose arguments name the file.
pub(super) fn example(root: &Path, stock: bool, build: impl Fn(&Path, &Path) -> Command) {
    let counts = Counts::new(root);
    let app = counts.built(EXAMPLE, "main", stock, build);
    counts.write("data", "Β β A b! ΟΣ");
    counts.write("bad", b"a \xff");
    counts.write("long", "β".repeat(65));
    let grants = ["--read=data", "--read=bad", "--read=long", "--read=absent"];
    for (words, expected) in [
        (&["data"][..], Ok(r#"[["a",1],["b!",1],["β",2],["ος",1]]"#)),
        (&["bad"], Err("Read(InvalidUtf8(byteOffset: 2))")),
        (&["long"], Err("WordTooLong()")),
        (&["absent"], Err("Read(NotFound)")),
        (&["other"], Err("Read(Denied)")),
        (&["data", "data"], Err("Usage()")),
    ] {
        let output = counts.compare(&app, &grants, words, "");
        match expected {
            Ok(table) => assert_eq!(text(&output), format!("{table}\n⟨result: Ok(())⟩\n")),
            Err(error) => {
                let message = format!("entry returned Err({error})");
                assert_eq!(failure(&output)["message"], message);
                assert_eq!(text(&output), "");
            }
        }
    }
}

/// Characters alone, before a final sigma and after one: the launcher has its
/// own tables for white space and case. The other planes have no character
/// with a case or that casing ignores.
pub(super) fn characters(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let counts = Counts::new(root);
    let app = counts.built(SOURCE, "entries", false, build);
    let mut contents = String::new();
    let planes = ('\0'..='\u{1ffff}').chain('\u{e0000}'..='\u{effff}');
    for ch in planes {
        contents.extend([ch, ' ', 'A', ch, 'Σ', ' ', 'Σ', ch, '\n']);
    }
    counts.write("data", contents);
    let output = counts.count(&app, 1 << 16, ROOMY);
    success(&output);
    assert!(output.stdout.len() > 5 << 20);
}

/// The calls on the file and the report, also when calls fail.
pub(super) fn devices(root: &Path, stock: bool, build: impl Fn(&Path, &Path) -> Command) {
    let counts = Counts::new(root);
    counts.write("data", "ab c\n");
    let file = counts.root.join("files/data");
    let app = counts.built(SOURCE, "entries", stock, build);
    let input = counts.root.join("input.json");
    let log = counts.root.join("trace");
    let traced = |program: &[OsString], rules: &[&str], limits: [i64; 3]| {
        fs::write(&input, json!(["data", 2, limits]).to_string()).unwrap();
        let mut strace = Command::new("/usr/bin/strace");
        strace
            .args(["-f", "-qq", "-P"])
            .arg(&file)
            .arg("-o")
            .arg(&log);
        strace.args(["-e", "trace=openat2,read,close"]);
        for rule in rules {
            strace.arg("-e").arg(format!("inject={rule}"));
        }
        strace.args(program).arg(counts.files());
        let output = strace
            .args(["--stdout", "--json", "--read=data"])
            .stdin(fs::File::open(&input).unwrap())
            .output()
            .expect("this test requires strace");
        let calls = fs::read_to_string(&log).unwrap();
        let calls = calls.lines().map(|line| {
            let (_, call) = line.split_once(' ').unwrap();
            let name = call.trim_start().split('(').next().unwrap();
            let result = call.rsplit_once(" = ").unwrap().1;
            let result = result.split(' ').next().unwrap();
            format!("{name} {result}")
        });
        let report = serde_json::from_slice::<Value>(&output.stderr).ok();
        (
            output.status,
            output.stdout,
            report,
            calls.collect::<Vec<_>>(),
        )
    };
    // A short chunk is read again until it is full or the file ends.
    let all = ["read 2", "read 2", "read 1", "read 0", "read 0", "close 0"];
    let failed_read = ["read 2", "read -1", "close 0"];
    let both = ["read 2", "read -1", "close -1"];
    let failed_close = ["read 2", "read 2", "read 1", "read 0", "read 0", "close -1"];
    let read = "read:error=EIO:when=2";
    let fine = [9, 9, 9];
    // Before Linux 7.2 a handle on the file is closed before the first read.
    let (.., calls) = traced(&app.programs[0], &[], fine);
    let handle = calls.iter().find(|call| !call.starts_with("open")) == Some(&"close 0".into());
    let close = ["close:error=EIO:when=1", "close:error=EIO:when=2"][usize::from(handle)];
    for (rules, limits, expected, operation, secondary) in [
        (&[][..], fine, &all[..], "", 0),
        // A word over the limit does not end the reads; the size limit does.
        (&[], [9, 1, 9], &all, "", 0),
        (
            &[],
            [3, 9, 9],
            &["read 2", "read 2", "close 0"],
            "unicodeWordFrequencies",
            0,
        ),
        (&[read], fine, &failed_read, "streamFile.read", 0),
        (&[close], fine, &failed_close, "streamFile.release", 0),
        (&[read, close], fine, &both, "streamFile.read", 1),
        (
            &[close],
            [1, 9, 9],
            &["read 2", "close -1"],
            "unicodeWordFrequencies",
            1,
        ),
    ] {
        let reference = traced(&app.programs[0], rules, limits);
        for program in &app.programs[1..] {
            assert_eq!(
                traced(program, rules, limits),
                reference,
                "{rules:?} {limits:?}"
            );
        }
        let (status, _, report, calls) = reference;
        let calls: Vec<_> = calls
            .iter()
            .filter(|call| !call.starts_with("open"))
            .collect();
        let (first, calls) = calls.split_at(usize::from(handle));
        assert!(first.iter().all(|call| *call == "close 0"), "{first:?}");
        assert_eq!(calls, expected, "{rules:?} {limits:?}");
        assert_eq!(status.success(), operation.is_empty());
        if let Some(report) = report {
            assert_eq!(report["operation"], operation);
            let cleanup = report["cleanup"].as_array().map_or(0, Vec::len);
            assert_eq!(cleanup, secondary, "{report}");
        }
    }
}
