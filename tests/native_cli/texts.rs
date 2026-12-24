//! Packaged text reads and file names that are paths, against the interpreter.
use super::{
    task_effects::{checked_heap, failure, limited, text},
    *,
};
use serde_json::json;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

const SOURCE: &str = "tests/fixtures/tasks/native-text-reads.tes";
const MIB_8: usize = 8 << 20;

struct Texts {
    root: PathBuf,
    /// The root, and a grant for each file but `secret`.
    grants: Vec<OsString>,
}

impl Texts {
    fn new(root: &Path) -> Self {
        let root = root.join("texts");
        let files = root.join("files");
        fs::create_dir_all(files.join("dir")).unwrap();
        let mut grants = vec!["--stdout".into(), "--json".into(), {
            let mut flag = OsString::from("--fs-root=");
            flag.push(&files);
            flag
        }];
        let long = "x".repeat(8191);
        let contents: [(&[u8], Vec<u8>); 17] = [
            (b"good", "héllo\n".into()),
            (b"empty", b"".into()),
            (b"nul", b"\0a\0".into()),
            (b"bom", "\u{feff}a".into()),
            (b"bad1", b"a\xffbcdefghi".into()),
            (b"bad5", b"abcde\xff".into()),
            (b"cut", b"ab\xe2\x82".into()),
            (b"surrogate", b"ab\xed\xa0\x80".into()),
            // A character, and then a malformed one, across two pieces.
            (
                b"split",
                [long.as_bytes(), "€".as_bytes(), b"\xff"].concat(),
            ),
            (b"edge", [long.as_bytes(), b"\xe2\x82"].concat()),
            (b"full", vec![b'x'; MIB_8]),
            (b"over", vec![b'x'; MIB_8 + 1]),
            (b"over-bad", [&vec![b'x'; MIB_8][..], b"\xff"].concat()),
            ("é".as_bytes(), b"accent".into()),
            (b"\xff\xfe", b"two odd bytes".into()),
            (b"\xff", b"one odd byte".into()),
            (b"secret", b"secret".into()),
        ];
        for (name, content) in contents {
            fs::write(files.join(OsStr::from_bytes(name)), content).unwrap();
            if name != b"secret" {
                let flag = [b"--read=", name].concat();
                grants.push(OsStr::from_bytes(&flag).into());
            }
        }
        symlink("good", files.join("link")).unwrap();
        grants.extend(
            ["absent", "dir", "link", "../good"].map(|name| format!("--read={name}").into()),
        );
        Self { root, grants }
    }

    fn built(&self, entry: &str, build: impl Fn(&Path, &Path) -> Command) -> PathBuf {
        let app = self.root.join(entry);
        let output = build(&source(), &app)
            .args(["--only", entry, "--native-effects"])
            .output()
            .unwrap();
        success(&output);
        app
    }

    /// Run both and return what the packaged program did.
    fn compare(&self, app: &Path, flags: &[OsString], words: &[&[u8]], input: &str) -> Output {
        let entry = app.file_name().unwrap();
        let mut reference = limited(Path::new(TESSERA));
        reference.arg("run").arg(source()).arg("--only").arg(entry);
        let mut program = limited(app);
        checked_heap(program.env_clear());
        let [expected, actual] = [&mut reference, &mut program].map(|command| {
            command.args(flags);
            if !words.is_empty() {
                command.args(["--args", "--"]);
                command.args(words.iter().map(|word| OsStr::from_bytes(word)));
            }
            call(command, Path::new(""), input)
        });
        assert_eq!(actual, expected, "{app:?} {input} {words:?}");
        actual
    }

    fn run(&self, app: &Path, name: &str, limit: i64) -> Output {
        self.compare(app, &self.grants, &[], &json!([name, limit]).to_string())
    }
}

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE)
}

/// The error that the entry returned.
fn returned(output: &Output) -> String {
    let message = failure(output)["message"].as_str().unwrap().to_owned();
    let error = message.strip_prefix("entry returned Err(");
    error
        .and_then(|rest| rest.strip_suffix(')'))
        .expect(&message)
        .to_owned()
}

/// Which check a read fails first, and what it returns.
pub(super) fn reads(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let texts = Texts::new(root);
    let kinds = texts.built("kinds", &build);
    for (name, limit, with, without) in [
        ("good", 7, "ok 6 héll", "ok 6 héll"),
        ("good", 6, "err LimitExceeded", "ok 6 héll"),
        ("empty", 0, "ok 0 ", "ok 0 "),
        ("nul", 3, "ok 3 \\0a\\0", "ok 3 \\0a\\0"),
        ("bom", 4, "ok 2 \\u{feff}a", "ok 2 \\u{feff}a"),
        // The first bad byte or the limit, whichever comes first.
        (
            "bad1",
            2,
            "err InvalidUtf8(byteOffset: 1)",
            "err InvalidUtf8(byteOffset: 1)",
        ),
        (
            "bad5",
            5,
            "err LimitExceeded",
            "err InvalidUtf8(byteOffset: 5)",
        ),
        (
            "cut",
            2,
            "err LimitExceeded",
            "err InvalidUtf8(byteOffset: 2)",
        ),
        (
            "cut",
            4,
            "err InvalidUtf8(byteOffset: 2)",
            "err InvalidUtf8(byteOffset: 2)",
        ),
        (
            "surrogate",
            9,
            "err InvalidUtf8(byteOffset: 2)",
            "err InvalidUtf8(byteOffset: 2)",
        ),
        (
            "split",
            8194,
            "err LimitExceeded",
            "err InvalidUtf8(byteOffset: 8194)",
        ),
        (
            "edge",
            8193,
            "err InvalidUtf8(byteOffset: 8191)",
            "err InvalidUtf8(byteOffset: 8191)",
        ),
        ("full", 1, "err LimitExceeded", "ok 8388608 xxxx"),
        (
            "over",
            MIB_8 as i64 + 1,
            "ok 8388609 xxxx",
            "err LimitExceeded",
        ),
        (
            "over-bad",
            i64::MAX,
            "err InvalidUtf8(byteOffset: 8388608)",
            "err LimitExceeded",
        ),
        // The grant, then the limit, then the file.
        ("secret", -1, "err Denied", "err Denied"),
        ("absent", -1, "err InvalidLimit", "err NotFound"),
        ("absent", 9, "err NotFound", "err NotFound"),
        ("dir", 9, "err Denied", "err Denied"),
        ("link", 9, "err Denied", "err Denied"),
        ("../good", 9, "err Denied", "err Denied"),
        ("", 9, "err Denied", "err Denied"),
        ("a\0b", 9, "err Denied", "err Denied"),
        ("é", 9, "ok 6 acce", "ok 6 acce"),
        // The stored form of the name FF, which a text cannot name.
        ("\0ff", 99, "err Denied", "err Denied"),
        ("\0good", 99, "err Denied", "err Denied"),
    ] {
        let output = texts.run(&kinds, name, limit);
        let [with, without] = [with, without].map(|text| format!("\"{text}\""));
        let expected = format!("before\n⟨result: ({with}, {with}, {without}, {without})⟩\n");
        assert_eq!(text(&output), expected, "{name:?} {limit}");
    }

    let one = texts.built("one", &build);
    assert_eq!(
        text(&texts.run(&one, "good", 7)),
        "read\n⟨result: Ok(\"héllo\\n\")⟩\n"
    );
    assert_eq!(
        returned(&texts.run(&one, "bad5", 9)),
        "InvalidUtf8(byteOffset: 5)"
    );
    let stopped = texts.built("stopped", &build);
    for (name, limit, committed, message) in [
        (
            "bad5",
            9,
            "before\n",
            "readText: InvalidUtf8(byteOffset: 5)",
        ),
        ("secret", 9, "before\n", "readText: Denied"),
        (
            "over",
            i64::MAX,
            "before\nafter\n",
            "readText: LimitExceeded",
        ),
    ] {
        let output = texts.run(&stopped, name, limit);
        assert_eq!(text(&output), committed);
        assert_eq!(failure(&output)["message"], message);
    }
    assert_eq!(
        text(&texts.run(&stopped, "good", 7)),
        "before\nafter\n⟨result: 12⟩\n"
    );

    // No root: refused before the input is read.
    let output = texts.compare(&kinds, &texts.grants[..2], &[], "malformed");
    let refused = failure(&output);
    assert_eq!(refused["class"], "missing_provider");
    assert_eq!(refused["operation"], "fs.read");
    assert!(output.stdout.is_empty());
}

/// The calls on the root and one file in order, without descriptors. With
/// `fault`, that read of the file fails.
fn calls(
    texts: &Texts,
    command: &[&OsStr],
    name: &str,
    fault: Option<usize>,
) -> (Output, Vec<String>) {
    let log = texts.root.join("trace");
    let files = texts.root.join("files");
    let mut strace = Command::new("/usr/bin/strace");
    strace.args(["-f", "-qq", "-o"]).arg(&log);
    strace.arg("-P").arg(files.join(name)).arg("-P").arg(&files);
    strace.args(["-e", "trace=openat,openat2,read,pread64,readv,close"]);
    if let Some(at) = fault {
        strace.args(["-e", &format!("inject=read:error=EIO:when={at}")]);
    }
    strace.args(command).args(&texts.grants);
    let input = json!([name, 1_000_000]).to_string();
    let output = call(&mut strace, Path::new("/usr/bin"), &input);
    let log = fs::read_to_string(&log).expect("this test requires strace");
    let call = |line: &str| {
        // `run` works on a second thread, so each line starts with a number.
        let line = line.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
        let (call, rest) = line.split_once('(').unwrap();
        let (args, result) = rest.rsplit_once(" = ").unwrap();
        if call.starts_with("open") {
            let result = if result.starts_with('-') {
                result
            } else {
                "opened"
            };
            let (_, args) = args.split_once(", ").unwrap();
            format!("{call} {args} {result}")
        } else {
            let (_, count) = args.rsplit_once(", ").unwrap_or_default();
            format!("{call} {count} {result}")
        }
    };
    (output, log.lines().map(call).collect())
}

/// The same calls in the same order, also when the device fails.
pub(super) fn devices(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let texts = Texts::new(root);
    let one = texts.built("one", &build);
    let source = source();
    let interpreted = [TESSERA, "run", source.to_str().unwrap(), "--only", "one"].map(OsStr::new);
    for (name, fault, message) in [
        ("good", None, None),
        ("bad1", None, Some("InvalidUtf8(byteOffset: 1)")),
        ("absent", None, Some("NotFound")),
        ("secret", None, Some("Denied")),
        ("split", Some(1), Some("Unavailable")),
        ("split", Some(2), Some("Unavailable")),
        // The read that finds the end.
        ("good", Some(2), Some("Unavailable")),
    ] {
        let (actual, made) = calls(&texts, &[one.as_os_str()], name, fault);
        let (expected, reference) = calls(&texts, &interpreted, name, fault);
        assert_eq!(
            (&actual, &made),
            (&expected, &reference),
            "{name} {fault:?}"
        );
        match message {
            None => success(&actual),
            Some(error) => assert_eq!(returned(&actual), error, "{name} {fault:?}"),
        }
        // A name without a grant is not looked up. An open file is closed.
        let quoted = format!("\"{name}\"");
        let opens = made.iter().filter(|call| call.contains(&quoted));
        assert_eq!(opens.count(), usize::from(name != "secret"), "{made:?}");
        let closes = made.iter().filter(|call| call.starts_with("close"));
        let opened = !matches!(name, "absent" | "secret");
        // Before Linux 7.2 the check of the root closes two handles, and each
        // file has a handle of its own as well.
        let handles = if made.iter().any(|call| call.contains("EINVAL")) {
            2 + usize::from(opened)
        } else {
            0
        };
        let expected = 1 + usize::from(opened) + handles;
        assert_eq!(closes.count(), expected, "{made:?}");
    }
}

/// Paths from texts and from the command line, stored and compared.
pub(super) fn names(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let texts = Texts::new(root);
    let others = texts.built("others", &build);
    for (name, limit, result) in [
        ("good", 7, Ok("(7, 7, 1)")),
        ("bad5", 9, Ok("(6, 6, 1)")),
        ("é", 6, Ok("(6, 6, 1)")),
        ("good", 3, Err("LimitExceeded")),
        ("\0fffe", 99, Err("Denied")),
        ("secret", 9, Err("Denied")),
    ] {
        let output = texts.run(&others, name, limit);
        match result {
            Ok(result) => assert_eq!(text(&output), format!("⟨result: Ok({result})⟩\n")),
            Err(error) => assert_eq!(returned(&output), error),
        }
    }

    let words = texts.built("words", &build);
    for (given, read, equal) in [
        (
            &[b"good".as_slice()][..],
            "\"ok 6 héll\"",
            "(false, false, true)",
        ),
        (&["é".as_bytes()], "\"ok 6 acce\"", "(false, true, true)"),
        // The text whose characters are the stored form of this name differs.
        (&[b"\xff\xfe"], "\"ok 13 two \"", "(false, false, true)"),
        (
            &[b"\xff", b"\xff\xfe", b"\xfe", b"\xff", b""],
            "\"ok 12 one \", \"ok 13 two \", \"err Denied\", \"ok 12 one \", \"err Denied\"",
            "(false, false, true), (false, false, false), (false, false, false), (false, false, true), (false, false, false)",
        ),
    ] {
        let output = texts.compare(&words, &texts.grants, given, "");
        assert_eq!(
            text(&output),
            format!("⟨result: Ok(([{read}], [{equal}]))⟩\n")
        );
    }

    let stored = texts.built("stored", &build);
    for (name, equal, read) in [
        ("good", "true, true, false, true", "ok 6 héll"),
        (
            "bad1",
            "true, false, false, true",
            "err InvalidUtf8(byteOffset: 1)",
        ),
        ("\0fffe", "true, false, true, true", "err Denied"),
    ] {
        let count = equal.matches("true").count() - 1;
        let count = if name == "good" {
            count + 1
        } else {
            1.min(count)
        };
        let expected = format!("⟨result: ([{equal}], {count}, true, Some((true, \"{read}\")))⟩\n");
        assert_eq!(text(&texts.run(&stored, name, 9)), expected);
    }
}

/// Failures with offsets as values, and reads in tasks.
pub(super) fn tasks(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let texts = Texts::new(root);
    let errors = texts.built("errors", &build);
    let bad = |offset: u32| format!("Err(InvalidUtf8(byteOffset: {offset}))");
    for (name, own, equal) in [
        ("bad5", bad(5), [true, true, true, false, false]),
        ("split", bad(8194), [true, false, true, false, true]),
        ("good", "Ok(6)".into(), [true, false, true, false, false]),
    ] {
        let all = format!("[{own}, {}, {own}, {}, {}]", bad(5), bad(1), bad(8194));
        let expected = format!("⟨result: ({all}, {equal:?}, Some({own}))⟩\n");
        assert_eq!(text(&texts.run(&errors, name, 9999)), expected);
    }
    let growing = texts.built("growing", &build);
    for (name, first, result) in [
        ("good", -2, "Ok(6)"),
        ("bom", 0, "Ok(2)"),
        ("full", 0, "Err(12)"),
    ] {
        let output = texts.run(&growing, name, first);
        if result.starts_with("Ok") {
            assert_eq!(text(&output), format!("⟨result: {result}⟩\n"));
        } else {
            failure(&output);
        }
    }

    let tasks = texts.built("tasks", &build);
    let output = texts.run(&tasks, "split", 9999);
    let expected = "⟨result: (\"err InvalidUtf8(byteOffset: 8194)\", \"ok 6 héll\")⟩\n";
    assert_eq!(text(&output), expected);
    let denied = texts.built("denied", &build);
    for (name, limit) in [("good", 9), ("good", -1), ("absent", 9)] {
        let output = texts.run(&denied, name, limit);
        assert_eq!(text(&output), "⟨result: (\"err Denied\", \"peer\")⟩\n");
    }
    let denied = texts.built("deniedStop", &build);
    let output = texts.run(&denied, "good", 9);
    let message = failure(&output)["message"].to_string();
    assert!(message.contains("readText: Denied"), "{message}");
    let cancelled = texts.built("cancelled", &build);
    for turns in [0, 1] {
        texts.run(&cancelled, "good", turns);
        texts.run(&cancelled, "bad1", turns);
    }
}

/// Paths are not a part of the entry's own values.
pub(super) fn refused(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let root = root.join("refused");
    fs::create_dir(&root).unwrap();
    for (name, program) in [
        (
            "result",
            "main(name) : String → Path ← path.fromText(name)\n",
        ),
        // Stored like a `Seq String`, which the launcher can show.
        (
            "sequence",
            "main(name) : String → Seq Path ← [path.fromText(name)]\n",
        ),
        (
            "nested",
            "main(name) : String → Seq (Option Path) ← [Some(path.fromText(name))]\n",
        ),
        (
            "argument",
            "main(at) : Path → Bool ← at = path.fromText(\"a\")\n",
        ),
    ] {
        let source = root.join(format!("{name}.tes"));
        let program = format!(
            "use std.path as path\nuse std.io (printOrFail)\n\n{}",
            program.replace("← ", "←\n  _ ← printOrFail(\"before\")\n  ")
        );
        fs::write(&source, program).unwrap();
        let app = root.join(name);
        let output = build(&source, &app)
            .args(["--native-effects", "--json"])
            .output()
            .unwrap();
        let failed = failure(&output);
        assert!(failed.to_string().contains("Path"), "{name}: {failed}");
        assert!(!app.exists());
    }
}
