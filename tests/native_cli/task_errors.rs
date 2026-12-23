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

/// Collections that hold errors: printed, compared, changed, and as the results
/// of groups, of which some are cancelled or fail.
pub(super) fn rows(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const SOURCE: &str = "tests/fixtures/tasks/native-error-rows.tes";
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE);
    let files = Files::new(root);
    let run = |entry: &str| {
        let app = built(root, &source, entry, &build);
        files.outputs(&app, &source, entry, &[0, 1, 2, 3, 4, 5])
    };
    let listed = "[Err(Denied), Err(Denied), Err(InvalidLimit), Err(NotFound), Ok(6), Err(Denied)]";
    assert_eq!(text(&run("listed")[0]), format!("⟨result: {listed}⟩\n"));
    for entry in ["shapes", "moved", "bare", "both"] {
        success(&run(entry)[0]);
    }
    // The same errors from other places, and then one that differs.
    let equal = run("equal");
    assert_eq!(
        text(&equal[1]),
        "⟨result: [true, true, false, true, true, true, true, true, false, true, false, true]⟩\n"
    );
    assert_eq!(
        text(&equal[0]),
        "⟨result: [true, false, true, true, false, true, false, true, false, false, false, true]⟩\n"
    );

    let grouped = run("grouped");
    assert_eq!(
        text(&grouped[1]),
        "grouped\n⟨result: [Err(Denied), Err(InvalidLimit), Err(NotFound), Ok(11), Err(Denied), Err(InvalidLimit)]⟩\n"
    );
    assert_eq!(failure(&grouped[5])["class"], "arithmetic");
    let cancelled = run("cancelled");
    assert_eq!(text(&cancelled[1]), "⟨result: (None, None, None)⟩\n");
    assert!(text(&cancelled[4]).contains("Some([Err(InvalidLimit), Err(NotFound)])"));

    // Two errors that are equal still name the read that made each.
    let program = fs::read_to_string(&source).unwrap();
    let reads: Vec<_> = (program.lines().zip(1..))
        .filter(|(line, _)| line.contains("tryReadBytes("))
        .map(|(_, at)| at)
        .collect();
    let outputs = run("main");
    for (output, read) in outputs.iter().zip([reads[0], reads[1], reads[0]]) {
        assert!(text(output).starts_with("true 4\n"));
        assert_eq!(failure(output)["related"][0]["line"], read);
    }
    success(&outputs[3]);
}

/// Bytes in collections and tasks: malformed and empty ones, printed, compared,
/// grown, and replaced while an older view is read.
pub(super) fn bytes(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const SOURCE: &str = "tests/fixtures/tasks/native-byte-rows.tes";
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE);
    let files = Files::new(root);
    let inputs = [0, 1, 2, 3, 4, 5];
    let run = |entry: &str| {
        let app = built(root, &source, entry, &build);
        files.outputs(&app, &source, entry, &inputs)
    };
    let pure = |entry: &str| {
        let app = root.join(format!("bytes-{entry}"));
        let only = ["--only", entry];
        success(&build(&source, &app).args(only).output().unwrap());
        inputs.map(|k| compare(&app, &source, &only, &[], &k.to_string()))
    };
    assert!(text(&pure("listed")[1]).starts_with("⟨result: [[], [169], [], [195, 169, "));
    for entry in ["shapes", "moved", "updated", "nested", "logged", "read"] {
        success(&pure(entry)[0]);
    }
    let app = root.join("both-rows");
    let only = ["--only", "both"];
    let mut command = build(&source, &app);
    success(&command.args(only).arg("--native-tasks").output().unwrap());
    for k in inputs {
        success(&compare(&app, &source, &only, &[], &k.to_string()));
    }
    let equal = pure("equal");
    assert_eq!(
        text(&equal[0]),
        "⟨result: [true, false, true, false, true, true, true, false, false, true, true]⟩\n"
    );
    assert_ne!(text(&equal[1]), text(&equal[0]));

    // `hello` and a line feed, in pieces of two bytes.
    let taken = run("taken");
    assert!(text(&taken[2]).starts_with("taking\n⟨result: Ok(([[104, 101], [108, 108]], "));
    assert!(text(&taken[0]).starts_with("taking\n⟨result: Ok(([], [(2, [104, 101]), "));

    let grouped = run("grouped");
    assert!(text(&grouped[0]).starts_with("grouped\n⟨result: [Err(NotFound), Ok([104, "));
    assert_eq!(failure(&grouped[5])["class"], "arithmetic");
    let cancelled = run("cancelled");
    assert!(text(&cancelled[4]).contains("Some([Ok([104, "));

    // Bytes in arguments, of which one is no byte.
    let app = root.join("sized-rows");
    let entry = ["--only", "sized"];
    success(&build(&source, &app).args(entry).output().unwrap());
    let sized = |input| compare(&app, &source, &entry, &[], input);
    assert_eq!(
        text(&sized("[[[195,255],[],[1]]]")),
        "⟨result: ([[195, 255], [], [1]], 3)⟩\n"
    );
    assert_eq!(text(&sized("[[]]")), "⟨result: ([], 0)⟩\n");
    failure(&sized("[[[256]]]"));
}

/// Chunks of a file and of an argument, folded and read as one document.
pub(super) fn chunks(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const DOCUMENT: &str = "{\"é\": [1, 2.5, \"\\n😀\"], \"\": null}\n";
    const FOLDED: &str = "use std.fs (streamFile)

main(size) : Int → Result (Int, Int) IOError ←
  chunks ← takeUpTo(1000, streamFile(size, \"json\"))?
  Ok((length(chunks), fold((n, chunk) ↦ n + length(chunk), 0, chunks)))
";
    const DECODED: &str = "use std.fs (streamFile)
use std.json (Error, Json, decodeChunks, defaults)

main(size) : Int → Result (Result Json Error) IOError ←
  chunks ← takeUpTo(1000, streamFile(size, \"json\"))?
  Ok(decodeChunks(chunks, defaults()))
";
    const COUNTED: &str = "use std.fs (streamFile)
use std.io (printOrFail)

main(size) : Int → Result Int IOError ←
  kept ← takeUpTo(2, streamFile(size, \"json\"))?
  _ ← printOrFail(f\"{length(kept)}\")
  chunks ← takeUpTo(1000, streamFile(size, \"json\"))?
  Ok(length(chunks))
";
    const GIVEN: &str = "use std.json (Error, Json, decodeChunks, defaults)

main(chunks) : Seq Bytes → Result Json Error ← decodeChunks(chunks, defaults())
";
    let files = root.join("chunk-files");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("json"), DOCUMENT).unwrap();
    let grants = [
        format!("--fs-root={}", files.display()),
        "--read=json".into(),
    ];
    let grants = grants.each_ref().map(String::as_str);
    let program = |name: &str, text: &str, profile: &[&str]| {
        let source = root.join(format!("chunks-{name}.tes"));
        fs::write(&source, text).unwrap();
        let app = root.join(format!("chunks-{name}"));
        success(&build(&source, &app).args(profile).output().unwrap());
        (app, source)
    };
    let read = |(app, source): &(PathBuf, PathBuf)| {
        // Pieces of one byte cut every character.
        let run = |size| compare(app, source, &[], &grants, size);
        assert_eq!(failure(&run("0"))["class"], "precondition");
        ["1", "3", "4096"].map(run)
    };
    let folded = read(&program("folded", FOLDED, &["--native-effects"]));
    let size = DOCUMENT.len();
    assert_eq!(
        text(&folded[0]),
        format!("⟨result: Ok(({size}, {size}))⟩\n")
    );
    failed_read(
        root,
        &grants,
        &program("counted", COUNTED, &["--native-effects"]),
    );
    let decoded = read(&program("decoded", DECODED, &["--native-effects"]));
    assert!(text(&decoded[0]).starts_with("⟨result: Ok(Ok("));
    assert_eq!(text(&decoded[0]), text(&decoded[1]));
    assert_eq!(text(&decoded[0]), text(&decoded[2]));

    let (app, source) = program("given", GIVEN, &[]);
    let given = [
        "[[[91,49],[],[93]]]",
        "[[[34,195],[169,34]]]",
        "[[[34,195],[34]]]",
        "[[]]",
    ]
    .map(|input| compare(&app, &source, &[], &[], input));
    assert!(text(&given[0]).starts_with("⟨result: Ok("));
    assert!(text(&given[1]).contains("\"é\""));
}

/// The device fails while a stream is read. The chunks before that are dropped.
fn failed_read(root: &Path, grants: &[&str], (app, source): &(PathBuf, PathBuf)) {
    const LIBRARY: &str = r#"
#define _GNU_SOURCE
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <stdio.h>
ssize_t read(int fd, void *to, size_t count) {
    static int reads;
    char link[64], path[4096];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t size = readlink(link, path, sizeof path - 1);
    if (size > 5 && !memcmp(path + size - 5, "/json", 5) && ++reads == atoi(getenv("FAIL_READ"))) {
        errno = EIO;
        return -1;
    }
    return syscall(SYS_read, fd, to, count);
}
"#;
    let code = root.join("read.c");
    let library = root.join("read.so");
    fs::write(&code, LIBRARY).unwrap();
    let mut compiler = Command::new("cc");
    compiler
        .args(["-shared", "-fPIC", "-o"])
        .args([&library, &code]);
    success(&compiler.output().unwrap());
    for read in ["1", "2", "4", "6", "99"] {
        let run = |mut command: Command| {
            command.env("LD_PRELOAD", &library).env("FAIL_READ", read);
            call(command.args(grants).args(["--stdout", "--json"]), root, "8")
        };
        let mut reference = limited(Path::new(TESSERA));
        reference.arg("run").arg(source);
        let actual = run(limited(app));
        assert_eq!(actual, run(reference), "{read}");
        if read != "99" {
            let failure = failure(&actual);
            assert_eq!(failure["message"], "streamFile.read: Unavailable");
        }
    }
}
