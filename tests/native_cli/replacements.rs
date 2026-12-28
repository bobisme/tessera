//! Packaged atomic replacement, against the interpreter and stock Rust. Files
//! are in a directory of this test's own under the build's target directory.
use super::{
    task_effects::{checked_heap, failure, limited, text},
    *,
};
use serde_json::json;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    os::unix::fs::{MetadataExt, PermissionsExt},
};
use tempfile::TempDir;
use tessera::modules::DirectoryProvider;

const SOURCE: &str = "tests/fixtures/tasks/native-replacements.tes";
const STORE: &str = "examples/persistent-store.tes";
const GRANTS: [&str; 10] = [
    "--read=file",
    "--read=.7317-x",
    "--write=file",
    "--write=new",
    "--write=sub/file",
    "--write=dir",
    "--write=link",
    "--write=hard",
    "--write=.7317-x",
    "--write=../file",
];

/// What a run left behind: each name with its mode and contents. The random
/// part of a staging name is dropped.
type Disk = Vec<(String, u32, Vec<u8>)>;

struct Files {
    directory: TempDir,
}

impl Files {
    /// `None` if this file system has no atomic replacement.
    fn new() -> Option<Self> {
        let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let provider = DirectoryProvider::open_root(directory.path());
        match provider.and_then(DirectoryProvider::with_atomic_replacement) {
            Ok(_) => Some(Self { directory }),
            Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
                eprintln!("atomic replacement unavailable: {error}");
                None
            }
            Err(error) => panic!("{error}"),
        }
    }

    /// The same files for each run, in a new directory.
    fn root(&self) -> TempDir {
        let root = tempfile::tempdir_in(self.directory.path()).unwrap();
        populate(root.path());
        root
    }

    fn built(&self, source: &str, entry: &str, build: impl Fn(&Path, &Path) -> Command) -> App {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(source);
        let packaged = self.directory.path().join(entry);
        let mut command = build(&source, &packaged);
        command.arg("--native-effects").args(only(&source, entry));
        success(&command.output().unwrap());
        App {
            source,
            entry: entry.into(),
            packaged,
        }
    }
}

/// A package has one entry and does not take the flag.
fn only<'a>(source: &Path, entry: &'a str) -> impl Iterator<Item = &'a str> {
    let words = ["--only", entry];
    let count = if source.is_dir() { 0 } else { words.len() };
    words.into_iter().take(count)
}

fn populate(root: &Path) {
    for (name, contents) in [
        ("file", "old"),
        ("target", "target"),
        (".7317-x", "staged"),
        ("store", r#"{"x":"1"}"#),
        ("broken", "{"),
    ] {
        fs::write(root.join(name), contents).unwrap();
    }
    fs::set_permissions(root.join("file"), fs::Permissions::from_mode(0o644)).unwrap();
    for directory in ["sub", "dir"] {
        fs::create_dir(root.join(directory)).unwrap();
    }
    fs::write(root.join("sub/file"), "old").unwrap();
    symlink("target", root.join("link")).unwrap();
    fs::hard_link(root.join("target"), root.join("hard")).unwrap();
}

fn disk(root: &Path) -> Disk {
    let mut disk: Disk = fs::read_dir(root)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().as_bytes().escape_ascii();
            let metadata = fs::symlink_metadata(&path).unwrap();
            let contents = if path.is_dir() {
                fs::read_dir(&path)
                    .unwrap()
                    .map(|inner| fs::read(inner.unwrap().path()).unwrap())
                    .collect::<Vec<_>>()
                    .concat()
            } else {
                fs::read(&path).unwrap()
            };
            (staged(&name.to_string()), metadata.mode(), contents)
        })
        .collect();
    disk.sort();
    disk
}

/// Replace the random part of every staging name.
fn staged(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(".7317-") {
        let (before, name) = rest.split_at(at + 6);
        out.push_str(before);
        let digits = name.bytes().take_while(u8::is_ascii_hexdigit).count();
        rest = if digits == 32 {
            out.push_str("RANDOM");
            &name[digits..]
        } else {
            name
        };
    }
    out + rest
}

fn contents(disk: &Disk, name: &str) -> Option<String> {
    let (.., bytes) = disk.iter().find(|(found, ..)| found == name)?;
    Some(String::from_utf8_lossy(bytes).into())
}

struct App {
    source: PathBuf,
    entry: String,
    packaged: PathBuf,
}

impl App {
    fn reference(&self) -> Vec<OsString> {
        let mut words = vec![TESSERA.into(), "run".into(), self.source.clone().into()];
        words.extend(only(&self.source, &self.entry).map(OsString::from));
        words
    }

    /// Run both on the same files and return what the packaged program did.
    fn compare_in(
        &self,
        roots: [&Path; 2],
        flags: &[&OsStr],
        words: Option<&[&[u8]]>,
        input: &str,
    ) -> (Output, Disk) {
        let programs = [self.reference(), vec![self.packaged.clone().into()]];
        let mut results = programs.iter().zip(roots).map(|(program, root)| {
            let mut command = limited(Path::new(&program[0]));
            if program.len() == 1 {
                checked_heap(command.env_clear());
            }
            command.args(&program[1..]).arg(fs_root(root)).arg("--json");
            command.args(flags);
            if let Some(words) = words {
                command.args(["--args", "--"]);
                command.args(words.iter().map(|word| OsStr::from_bytes(word)));
            }
            (call(&mut command, Path::new(""), input), disk(root))
        });
        let expected = results.next().unwrap();
        let actual = results.next().unwrap();
        assert_eq!(actual, expected, "{} {input} {flags:?}", self.entry);
        actual
    }

    fn compare(&self, files: &Files, flags: &[&str], input: &str) -> (Output, Disk) {
        let roots = [files.root(), files.root()];
        let flags: Vec<_> = flags.iter().map(OsStr::new).collect();
        self.compare_in(roots.each_ref().map(TempDir::path), &flags, None, input)
    }

    fn run(&self, files: &Files, name: &str, last: impl serde::Serialize) -> (Output, Disk) {
        let mut flags = vec!["--stdout"];
        flags.extend(GRANTS);
        self.compare(files, &flags, &json!([name, last]).to_string())
    }
}

fn fs_root(root: &Path) -> OsString {
    let mut flag = OsString::from("--fs-root=");
    flag.push(root);
    flag
}

/// Who may replace what, and what is left.
pub(super) fn names(build: impl Fn(&Path, &Path) -> Command) {
    let Some(files) = Files::new() else { return };
    let before = disk(files.root().path());
    let kinds = files.built(SOURCE, "kinds", &build);
    for (name, shown) in [
        ("file", "(Ok(()), \"new\", Ok(()), \"newnew\")"),
        // Granted to write, not to read.
        ("new", "(Ok(()), \"err Denied\", Ok(()), \"err Denied\")"),
        ("link", "(Ok(()), \"err Denied\", Ok(()), \"err Denied\")"),
        ("hard", "(Ok(()), \"err Denied\", Ok(()), \"err Denied\")"),
    ] {
        let (output, after) = kinds.run(&files, name, "new");
        assert_eq!(text(&output), format!("⟨result: {shown}⟩\n"), "{name}");
        // A new file with a mode of its own. A link is replaced, not followed.
        let (_, mode, bytes) = after.iter().find(|(found, ..)| found == name).unwrap();
        assert_eq!((mode & !0o600, &bytes[..]), (0o100_000, &b"newnew"[..]));
        let others = |disk: &Disk| {
            let mut disk = disk.clone();
            disk.retain(|(found, ..)| found != name);
            disk
        };
        assert_eq!(others(&after), others(&before), "{name}");
    }
    let denied = "Err(Denied), \"err Denied\"";
    for name in [
        "other",
        "sub/file",
        "dir",
        ".7317-x",
        "../file",
        "./file",
        "",
        ".",
        "..",
        "a\0b",
        // The stored form of the name `file`, and a text that looks like it.
        "\u{0}66696c65",
    ] {
        let (output, after) = kinds.run(&files, name, "new");
        let expected = format!("⟨result: ({denied}, {denied})⟩\n");
        assert_eq!(text(&output), expected, "{name:?}");
        assert_eq!(after, before, "{name:?}");
    }

    let one = files.built(SOURCE, "one", &build);
    let input = json!(["file", ""]).to_string();
    let (output, after) = one.compare(&files, &["--stdout", "--write=file"], &input);
    assert_eq!(text(&output), "before\n⟨result: Ok(())⟩\n");
    assert_eq!(contents(&after, "file").as_deref(), Some(""));
    for (flags, committed, message) in [
        (
            &["--stdout", "--read=file"][..],
            "before\n",
            "entry returned Err(Denied)",
        ),
        (&["--stdout"], "before\n", "entry returned Err(Denied)"),
        (
            &["--stdout", "--write=file", "--write=file"],
            "",
            "duplicate write grant \"file\"",
        ),
        (
            &["--stdout", "--write="],
            "",
            "--write=NAME requires an exact file name",
        ),
    ] {
        let (output, after) = one.compare(&files, flags, &input);
        assert_eq!(text(&output), committed);
        assert_eq!(failure(&output)["message"], message);
        assert_eq!(after, before);
    }

    // The operator cannot grant more than the package allows to write. What it
    // may read does not count.
    let package = files.directory.path().join("package");
    fs::create_dir_all(package.join("src")).unwrap();
    let program = fs::read_to_string(&kinds.source).unwrap();
    let program = program.replace("pub kinds(", "main(");
    fs::write(package.join("src/main.tes"), program).unwrap();
    fs::write(
        package.join("tessera.toml"),
        "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nreads = ['file']\nwrites = ['new']\n",
    )
    .unwrap();
    let ceiling = files.built(package.to_str().unwrap(), "main", &build);
    let (output, after) = ceiling.run(&files, "file", "new");
    let expected = "⟨result: (Err(Denied), \"old\", Err(Denied), \"old\")⟩\n";
    assert_eq!(text(&output), expected);
    assert_eq!(after, before);
    let (output, after) = ceiling.run(&files, "new", "new");
    let expected = "⟨result: (Ok(()), \"err Denied\", Ok(()), \"err Denied\")⟩\n";
    assert_eq!(text(&output), expected);
    assert_eq!(contents(&after, "new").as_deref(), Some("newnew"));

    // Without a root both stop before the input is read.
    let [expected, actual] = [one.reference(), vec![one.packaged.clone().into()]].map(|program| {
        let mut command = limited(Path::new(&program[0]));
        command.args(&program[1..]).args(["--stdout", "--json"]);
        call(&mut command, Path::new(""), "malformed")
    });
    assert_eq!(actual, expected);
    let refused = failure(&actual);
    assert_eq!(refused["class"], "missing_provider");
    assert_eq!(refused["operation"], "fs.replace_atomic");
    assert!(actual.stdout.is_empty());

    // A program that may replace files never sees staging files.
    let maybe = files.built(SOURCE, "maybe", &build);
    let (output, _) = maybe.run(&files, ".7317-x", false);
    assert_eq!(failure(&output)["message"], "entry returned Err(Denied)");
    let (output, _) = maybe.run(&files, "file", false);
    assert_eq!(text(&output), "⟨result: Ok([111, 108, 100])⟩\n");

    let open = files.built(SOURCE, "open", &build);
    let (output, after) = open.run(&files, "file", "new");
    assert_eq!(text(&output), "⟨result: Ok(([111], [108, 100]))⟩\n");
    assert_eq!(contents(&after, "file").as_deref(), Some("new"));

    let words = files.built(SOURCE, "words", &build);
    let long = [b'n'; 256];
    let given = [b"g\xff".as_slice(), &long[..255], &long, b""];
    let grants: Vec<_> = given[..3]
        .iter()
        .map(|name| [b"--write=", *name].concat())
        .collect();
    let grants: Vec<_> = grants.iter().map(|flag| OsStr::from_bytes(flag)).collect();
    let roots = [files.root(), files.root()];
    let roots = roots.each_ref().map(TempDir::path);
    let (output, after) = words.compare_in(roots, &grants, Some(&given), "[\"new\"]");
    assert_eq!(
        text(&output),
        "⟨result: Ok([Ok(()), Ok(()), Err(Unavailable), Err(Denied)])⟩\n"
    );
    assert_eq!(contents(&after, "g\\xff").as_deref(), Some("new"));
    assert_eq!(after.len(), before.len() + 2);
}

/// A file system without the operation: nothing is created on it.
pub(super) fn unsupported(build: impl Fn(&Path, &Path) -> Command) {
    let Some(files) = Files::new() else { return };
    // Memory-backed on ordinary Linux hosts.
    let memory = || tempfile::tempdir_in("/dev/shm");
    let (Ok(first), Ok(second)) = (memory(), memory()) else {
        return;
    };
    let roots = [first.path(), second.path()];
    if DirectoryProvider::open_root(roots[0])
        .and_then(DirectoryProvider::with_atomic_replacement)
        .is_ok()
    {
        return;
    }
    for root in roots {
        populate(root);
    }
    let before = disk(roots[0]);
    let kinds = files.built(SOURCE, "kinds", &build);
    let grants = GRANTS.map(OsStr::new);
    let (output, after) = kinds.compare_in(roots, &grants, None, r#"["file","new"]"#);
    let unavailable = "Err(Unavailable), \"old\"";
    let expected = format!("⟨result: ({unavailable}, {unavailable})⟩\n");
    assert_eq!(text(&output), expected);
    assert_eq!(after, before);
    // The name is checked before the file system.
    for name in [".7317-x", "sub/file", "../file"] {
        let input = json!([name, "new"]).to_string();
        let (output, after) = kinds.compare_in(roots, &grants, None, &input);
        let denied = "Err(Denied), \"err Denied\"";
        let expected = format!("⟨result: ({denied}, {denied})⟩\n");
        assert_eq!(text(&output), expected, "{name}");
        assert_eq!(after, before);
    }
}

/// The calls on the root and the files in it, in order. `rule` fails one of
/// them or kills the program when it starts one.
fn traced(files: &Files, program: &[OsString], rule: Option<&str>) -> (Output, Disk, Vec<String>) {
    let root = files.root();
    let log = files.directory.path().join("trace");
    let input = files.directory.path().join("input.json");
    fs::write(&input, r#"["file","new"]"#).unwrap();
    let mut strace = Command::new("/usr/bin/strace");
    strace.args(["-f", "-qq", "-y", "-o"]).arg(&log);
    strace.args([
        "-e",
        "trace=openat2,write,fsync,fdatasync,renameat,renameat2,unlinkat,close",
    ]);
    if let Some(rule) = rule {
        strace.arg("-e").arg(format!("inject={rule}"));
    }
    strace.args(program).arg(fs_root(root.path()));
    strace.args(["--stdout", "--json", "--write=file"]);
    let output = strace
        .stdin(fs::File::open(&input).unwrap())
        .output()
        .expect("this test requires strace");
    let log = fs::read_to_string(&log).unwrap();
    let root_name = root.path().to_str().unwrap();
    let calls = log.lines().filter(|line| line.contains(root_name));
    let calls = calls.map(|line| {
        let line = staged(&line.replace(root_name, "ROOT"));
        // Without the process and the descriptors' numbers.
        let (_, line) = line.split_once(' ').unwrap();
        let mut out = String::new();
        for part in line.trim_start().split_inclusive('<') {
            let number = part
                .trim_end_matches('<')
                .trim_end_matches(char::is_numeric);
            out.push_str(if part.ends_with('<') { number } else { part });
            if part.ends_with('<') {
                out.push('<');
            }
        }
        out
    });
    let calls = calls.collect();
    (output, disk(root.path()), calls)
}

/// The same calls in the same order as `run` and as a stock build, also when a
/// call fails, and the same files after each failure and each kill.
pub(super) fn devices(stock: bool, build: impl Fn(&Path, &Path) -> Command) {
    let Some(files) = Files::new() else { return };
    let one = files.built(SOURCE, "one", &build);
    let mut programs = vec![one.reference(), vec![one.packaged.clone().into()]];
    if let Some(rust) = rust_backend::asked().filter(|_| stock) {
        let app = files.directory.path().join("stock");
        let mut command = Command::new(TESSERA);
        command
            .args(["build", "--backend", rust])
            .arg(&one.source)
            .args(["--only", "one"]);
        success(&command.arg("-o").arg(&app).output().unwrap());
        programs.push(vec![app.into()]);
    }
    let compare = |rule| {
        let [reference, others @ ..] = &programs[..] else {
            unreachable!()
        };
        let expected = traced(&files, reference, rule);
        let [packaged, stock @ ..] = others else {
            unreachable!()
        };
        assert_eq!(traced(&files, packaged, rule), expected, "{rule:?}");
        for program in stock {
            // Stock orders the fields of a report differently.
            let parsed = |(output, disk, calls): (Output, Disk, Vec<String>)| {
                let error = serde_json::from_slice::<serde_json::Value>(&output.stderr).ok();
                (output.status, output.stdout, error, disk, calls)
            };
            let actual = parsed(traced(&files, program, rule));
            let (output, disk, calls) = &expected;
            let expected = parsed((output.clone(), disk.clone(), calls.clone()));
            assert_eq!(actual, expected, "{rule:?}");
        }
        expected
    };

    let (output, after, calls) = compare(None);
    success(&output);
    assert_eq!(contents(&after, "file").as_deref(), Some("new"));
    let names: Vec<_> = calls
        .iter()
        .map(|call| {
            let of_file = call.contains("ROOT/.7317-RANDOM>") && !call.starts_with("openat2");
            let name = call.split_once('(').unwrap().0;
            format!("{name} {}", if of_file { "file" } else { "root" })
        })
        .collect();
    // The check of the root, the set-up, and the replacement: the file is
    // durable before it gets its name, and the name before this returns.
    let older = calls[0].contains("EINVAL");
    let check: &[_] = if older {
        // Before Linux 7.2 the check opens the root twice more.
        &["openat2 root", "openat2 root", "close root", "close root"]
    } else {
        &["openat2 root"]
    };
    let order = [
        "fsync root",
        "openat2 root",
        "write file",
        "fsync file",
        "close file",
        "renameat root",
        "fsync root",
        "close root",
    ];
    assert_eq!(names, [check, &order].concat(), "{calls:#?}");
    // The open of the staging file, as a condition on the count of its kind.
    let opens = calls.iter().filter(|call| call.starts_with("openat2"));
    let staging = 1 + opens
        .clone()
        .position(|call| call.contains("\".7317-RANDOM\""))
        .unwrap();
    let staged_open = |fault: &str| format!("openat2:{fault}:when={staging}");
    let [full, denied, killed] = ["error=ENOSPC", "error=EACCES", "signal=KILL"].map(staged_open);

    let new = Some("new".to_owned());
    let old = Some("old".to_owned());
    // The first `write` is the program's own output.
    for (rule, message, file) in [
        ("fsync:error=EIO:when=1", "Unavailable", &old),
        (full.as_str(), "DiskFull", &old),
        (denied.as_str(), "Denied", &old),
        ("write:error=EDQUOT:when=2", "DiskFull", &old),
        ("write:error=EIO:when=2", "Unavailable", &old),
        ("write:retval=0:when=2", "NoProgress", &old),
        ("write:error=EINTR:when=2", "", &new),
        ("fsync:error=ENOSPC:when=2", "DiskFull", &old),
        ("fsync:error=EIO:when=2", "Unavailable", &old),
        ("renameat:error=EACCES:when=1", "Denied", &old),
        ("renameat:error=EIO:when=1", "CommitDurabilityUnknown", &old),
        ("fsync:error=EIO:when=3", "CommitDurabilityUnknown", &new),
        ("fsync:error=ENOSPC:when=3", "CommitDurabilityUnknown", &new),
    ] {
        let (output, after, calls) = compare(Some(rule));
        let all = calls.join("\n");
        assert!(all.contains("(INJECTED)"), "{rule} {all}");
        if message.is_empty() {
            success(&output);
        } else {
            let expected = format!("entry returned Err({message})");
            assert_eq!(failure(&output)["message"], expected, "{rule}");
        }
        assert_eq!(contents(&after, "file"), *file, "{rule}");
        assert_eq!(contents(&after, ".7317-RANDOM"), None, "{rule}");
    }

    // A kill leaves the old or the new file, and perhaps a staging file.
    for (rule, file, staging) in [
        (killed.as_str(), &old, None),
        ("write:signal=KILL:when=2", &old, Some("")),
        ("fsync:signal=KILL:when=2", &old, Some("new")),
        ("renameat:signal=KILL:when=1", &old, Some("new")),
        ("fsync:signal=KILL:when=3", &new, None),
    ] {
        let (output, after, _) = compare(Some(rule));
        assert!(!output.status.success(), "{rule}");
        assert_eq!(contents(&after, "file"), *file, "{rule}");
        let left = contents(&after, ".7317-RANDOM");
        assert_eq!(left.as_deref(), staging, "{rule}");
    }
}

pub(super) fn tasks(build: impl Fn(&Path, &Path) -> Command) {
    let Some(files) = Files::new() else { return };
    let right = files.built(SOURCE, "right", &build);
    let (output, after) = right.run(&files, "file", "new");
    let expected = "⟨result: (Some(Err(Denied)), Some(Ok(())))⟩\n";
    assert_eq!(text(&output), expected);
    assert_eq!(contents(&after, "file").as_deref(), Some("new!"));
    let many = files.built(SOURCE, "many", &build);
    let (output, _) = many.run(&files, "file", "new");
    let expected = "⟨result: ([Ok(()), Ok(()), Ok(())], \"new3\")⟩\n";
    assert_eq!(text(&output), expected);

    // Nothing is written after the cancellation, and nothing is taken back.
    let cancelled = files.built(SOURCE, "cancelled", &build);
    for (turns, left) in [(0, "old"), (1, "first")] {
        let (output, after) = cancelled.run(&files, "file", turns);
        assert_eq!(text(&output), "⟨result: (None, \"ended\")⟩\n");
        assert_eq!(contents(&after, "file").as_deref(), Some(left));
    }
    let peer = files.built(SOURCE, "peer", &build);
    let (output, after) = peer.compare(&files, &GRANTS, r#"["file"]"#);
    assert_eq!(failure(&output)["class"], "arithmetic");
    assert_eq!(contents(&after, "file").as_deref(), Some("first"));
}

/// A reader beside a writer finds whole files only. The writer runs again if
/// the reader was too slow to see both contents.
pub(super) fn readers(build: impl Fn(&Path, &Path) -> Command) {
    let Some(files) = Files::new() else { return };
    let again = files.built(SOURCE, "again", &build);
    let root = files.root();
    let file = root.path().join("file");
    let mut found = [0; 2];
    for _ in 0..20 {
        let mut writer = limited(&again.packaged)
            .arg(fs_root(root.path()))
            .arg("--write=file")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = writer.stdin.take().unwrap();
        input.write_all(b"[\"file\",60]").unwrap();
        drop(input);
        while writer.try_wait().unwrap().is_none() {
            let bytes = fs::read(&file).unwrap();
            if bytes == b"old" {
                continue;
            }
            assert_eq!(bytes.len(), 1 << 18);
            assert!(bytes.iter().all(|byte| *byte == bytes[0]));
            found[usize::from(bytes[0] - b'0')] += 1;
        }
        let output = writer.wait_with_output().unwrap();
        success(&output);
        assert_eq!(text(&output), "⟨result: 60⟩\n");
        if found.iter().all(|&count| count > 0) {
            return;
        }
    }
    panic!("the reader never saw both contents: {found:?}");
}

pub(super) fn store(build: impl Fn(&Path, &Path) -> Command) {
    let Some(files) = Files::new() else { return };
    let store = files.built(STORE, "main", &build);
    let before = disk(files.root().path());
    let every = ["--read=store", "--write=store", "--read=broken"];
    for (input, flags, result, left) in [
        (
            json!(["put", "store", "é", "2\n"]),
            &every[..],
            "Ok(Saved())",
            Some("{\"x\":\"1\",\"é\":\"2\\n\"}"),
        ),
        (
            json!(["get", "store", "x", ""]),
            &every,
            "Ok(Found(\"1\"))",
            None,
        ),
        (
            json!(["get", "store", "y", ""]),
            &every,
            "Ok(Missing())",
            None,
        ),
        (
            json!(["put", "store", "x", "2"]),
            &every[..1],
            "Err(Replace(Denied))",
            None,
        ),
        (
            json!(["put", "store", "x", "2"]),
            &every[1..],
            "Err(Read(Denied))",
            None,
        ),
        (
            json!(["put", "broken", "x", "2"]),
            &every,
            "Err(InvalidJson(",
            None,
        ),
        (json!(["", "store", "x", "2"]), &every, "Err(Usage())", None),
    ] {
        let (output, after) = store.compare(&files, flags, &input.to_string());
        if result.starts_with("Ok") {
            assert_eq!(text(&output), format!("⟨result: {result}⟩\n"));
        } else {
            let message = failure(&output)["message"].to_string();
            assert!(message.contains(result), "{input} {message}");
        }
        match left {
            Some(left) => assert_eq!(contents(&after, "store").as_deref(), Some(left)),
            None => assert_eq!(after, before),
        }
    }
    let output = call(
        limited(&store.packaged).args(["--json"]),
        Path::new(""),
        "malformed",
    );
    let refused = failure(&output);
    assert_eq!(refused["class"], "missing_provider");
}
