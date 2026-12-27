//! `std.fs.writeText`, `rename` and their `try` forms in packaged builds,
//! against `tessera run`: what they print, and what they leave in the directory.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;
#[path = "support/run_and_builds.rs"]
mod run_and_builds;

use packaged::{Packaged, text};
use run_and_builds::Engines;
use std::{
    ffi::{CString, OsStr, OsString},
    fs,
    os::unix::{
        ffi::OsStrExt as _,
        fs::{MetadataExt as _, PermissionsExt as _, symlink},
    },
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// The directory of a program, with one of everything. `outside` is not in it.
struct Files {
    parent: tempfile::TempDir,
    /// What the last comparison left.
    after: std::cell::RefCell<Vec<String>>,
}

impl Files {
    fn new() -> Self {
        let parent = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        Self {
            parent,
            after: Default::default(),
        }
    }

    fn root(&self) -> PathBuf {
        self.parent.path().join("root")
    }

    fn flag(&self) -> OsString {
        let mut flag = OsString::from("--fs-root=");
        flag.push(self.root());
        flag
    }

    fn reset(&self) {
        let root = self.root();
        let _ = fs::remove_dir_all(&root);
        fs::write(self.parent.path().join("outside"), "outside").unwrap();
        for directory in ["", "dir", "dir/sub"] {
            fs::create_dir(root.join(directory)).unwrap();
        }
        for (name, mode) in [
            ("a", 0o640),
            ("ro", 0o444),
            ("b", 0o666),
            (".7317-x", 0o600),
        ] {
            fs::write(root.join(name), format!("old {name}")).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        fs::write(root.join("dir/in"), "in").unwrap();
        fs::hard_link(root.join("b"), root.join("hard")).unwrap();
        for (target, link) in [
            ("a", "link"),
            ("../outside", "escape"),
            ("no", "dangling"),
            ("dir", "way"),
        ] {
            symlink(target, root.join(link)).unwrap();
        }
        let fifo = CString::new(root.join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: the name ends with a NUL.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    }

    /// Every entry with its mode and contents, and the file outside.
    fn state(&self) -> Vec<String> {
        fn list(directory: &Path, all: &mut Vec<String>) {
            for entry in fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                let kind = metadata.file_type();
                let contents = if kind.is_symlink() {
                    fs::read_link(&path).unwrap().into_os_string()
                } else if kind.is_file() {
                    // A file may have a mode that forbids this.
                    let contents = fs::read(&path).unwrap_or(b"unreadable".into());
                    OsStr::from_bytes(&contents).to_owned()
                } else {
                    OsString::new()
                };
                let links = if kind.is_dir() { 0 } else { metadata.nlink() };
                all.push(format!(
                    "{path:?} {:o} {links} {contents:?}",
                    metadata.mode()
                ));
                if kind.is_dir() {
                    list(&path, all);
                }
            }
        }
        let mut all = vec![fs::read_to_string(self.parent.path().join("outside")).unwrap()];
        list(&self.root(), &mut all);
        all.sort();
        all
    }

    /// Each engine starts from the same files. Return what `run` printed, and
    /// whether it changed a file.
    fn compare(
        &self,
        program: &Engines,
        input: &str,
        prepare: impl Fn(&mut Command),
    ) -> (Output, bool) {
        self.reset();
        let before = self.state();
        let mut after = None;
        let mut states = std::cell::RefCell::new(Vec::new());
        let argument = self.parent.path().join("input");
        fs::write(&argument, input).unwrap();
        let output = program.compare_on(&[argument.to_str().unwrap()], |command| {
            self.reset();
            prepare(command);
            let output = packaged::call(command, "");
            states.borrow_mut().push(self.state());
            output
        });
        for state in states.get_mut() {
            let expected = after.get_or_insert_with(|| state.clone());
            assert_eq!(state, expected, "{:?} {input}", program.source);
        }
        let after = after.unwrap();
        let changed = after != before;
        self.after.replace(after);
        (output, changed)
    }
}

const TRY: &str = "use std.fs
main(name: String, text: String) → Result Unit IOError ← fs.tryWriteText(name, text)
";
const STOP: &str = "use std.fs
main(name: String, text: String) → Unit ← fs.writeText(name, text)
";
const PATHS: &str = "use std.fs
use std.path (fromText)
main(name: String, text: String) → Result Unit IOError ← fs.tryWriteText(fromText(name), text)
";

/// Each kind of name and file, for both functions and for a `Path`.
#[test]
fn files_and_errors_are_those_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let programs = [("try", TRY), ("stop", STOP), ("paths", PATHS)];
    let programs = programs.map(|(name, source)| Engines::new(&packaged, name, source));
    for (name, error) in [
        ("a", ""),
        ("new", ""),
        ("dir/new", ""),
        ("dir/sub/new", ""),
        (".7317-x", ""),
        (".7317-new", ""),
        ("λ", ""),
        (" ", ""),
        ("--stdout", ""),
        ("no/new", "NotFound"),
        ("dir", "Denied"),
        ("a/new", "Denied"),
        ("link", "Denied"),
        ("escape", "Denied"),
        ("dangling", "Denied"),
        ("way/in", "Denied"),
        ("hard", "Denied"),
        ("b", "Denied"),
        ("fifo", "Denied"),
        ("ro", "Denied"),
        ("../outside", "Denied"),
        ("./a", "Denied"),
        ("dir//new", "Denied"),
        ("dir/", "Denied"),
        ("/a", "Denied"),
        (".", "Denied"),
        ("..", "Denied"),
    ] {
        for (at, program) in programs.iter().enumerate() {
            let input = format!("[{name:?}, \"é\\u0000\\n\"]");
            for json in [false, true] {
                let (output, changed) = files.compare(program, &input, |command| {
                    command.arg(files.flag()).arg(format!("--write={name}"));
                    command.args(json.then_some("--json"));
                });
                // Root may write a file that nobody may.
                // SAFETY: this only asks.
                if name == "ro" && unsafe { libc::geteuid() } == 0 {
                    continue;
                }
                let shown = text(&output.stdout).to_owned() + text(&output.stderr);
                assert!(shown.contains(error), "{name} {at}: {output:?}");
                assert_eq!(changed, error.is_empty(), "{name} {at}");
                assert_eq!(output.status.success(), error.is_empty(), "{name} {at}");
                let stopped =
                    shown.contains("writeText: ") || shown.contains("\"operation\":\"writeText\"");
                assert_eq!(stopped, at == 1 && !error.is_empty(), "{name}: {shown}");
            }
        }
    }
}

/// Only an exact write grant counts, and it is needed before anything else.
#[test]
fn grants_and_launches_are_those_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let programs = [("try", TRY), ("stop", STOP), ("paths", PATHS)];
    let programs = programs.map(|(name, source)| Engines::new(&packaged, name, source));
    for (name, root, flags, expected) in [
        ("a", true, &[][..], "Denied"),
        ("a", true, &["--read=a"], "Denied"),
        ("a", true, &["--write=b", "--write=new"], "Denied"),
        (
            "a",
            true,
            &["--write=dir/a", "--write=a/b", "--write=A"],
            "Denied",
        ),
        ("a", true, &["--write=b", "--write=a"], ""),
        ("", true, &["--write=a"], "Denied"),
        ("a\\u0000", true, &["--write=a"], "Denied"),
        // The text form of a Path has this shape. As a String it is no name.
        ("\\u000061", true, &["--write=a"], "Denied"),
        ("a", false, &[], "no provider bound for fs.write"),
        (
            "a",
            false,
            &["--write=a"],
            "--write=NAME requires --fs-root=DIR",
        ),
        (
            "a",
            true,
            &["--write="],
            "--write=NAME requires an exact file name",
        ),
        (
            "a",
            true,
            &["--write=a", "--write=a"],
            "duplicate write grant",
        ),
    ] {
        for program in &programs {
            for json in [false, true] {
                let input = format!("[\"{name}\", \"new\"]");
                let (output, changed) = files.compare(program, &input, |command| {
                    command.args(root.then(|| files.flag())).args(flags);
                    command.args(json.then_some("--json"));
                });
                let shown = text(&output.stdout).to_owned() + text(&output.stderr);
                assert!(shown.contains(expected), "{name:?} {flags:?}: {output:?}");
                assert_eq!(changed, expected.is_empty(), "{name:?} {flags:?}");
            }
        }
    }
}

/// A name that is not UTF-8 comes from an argument.
#[test]
fn a_path_keeps_its_bytes() {
    let packaged = Packaged::new();
    let files = Files::new();
    let source = "use std.fs
use std.cli (args)
use std.path (fromNative)
main(text: String) → Result Unit IOError ←
  words ← args()?
  fs.tryWriteText(fromNative(words[0]), text)
";
    let program = Engines::new(&packaged, "bytes", source);
    for (name, granted, changes) in [
        (&b"odd\xff\xfe"[..], &b"odd\xff\xfe"[..], true),
        (b"odd\xff\xfe", b"odd\xff", false),
        (b"\xed\xa0\x80", b"\xed\xa0\x80", true),
        (b"a", b"a", true),
        (b"dir/\xff", b"dir/\xff", true),
    ] {
        let (output, changed) = files.compare(&program, "[\"new\"]", |command| {
            let mut grant = OsString::from("--write=");
            grant.push(OsStr::from_bytes(granted));
            command.arg("--args").arg(files.flag()).arg(grant);
            command.arg("--").arg(OsStr::from_bytes(name));
        });
        assert_eq!(changed, changes, "{name:?}: {output:?}");
    }
}

/// The names of unfinished replacements are free in a program without any.
#[test]
fn staging_names_are_reserved_only_beside_replacements() {
    let packaged = Packaged::new();
    let files = Files::new();
    let source = "use std.fs
main(name: String, text: String) → Result Unit IOError ←
  if text = \"never\" then fs.replaceFileAtomic(\"b\", encodeUtf8(text)) else fs.tryWriteText(name, text)
";
    let program = Engines::new(&packaged, "beside", source);
    for (name, changes) in [("a", true), (".7317-x", false), (".7317-new", false)] {
        let (output, changed) =
            files.compare(&program, &format!("[\"{name}\", \"x\"]"), |command| {
                command.arg(files.flag()).arg(format!("--write={name}"));
            });
        assert_eq!(changed, changes, "{name}: {output:?}");
    }
}

/// A new file has no bit that the umask takes, and an old one keeps its mode.
#[test]
fn modes_are_those_of_run() {
    use std::os::unix::process::CommandExt as _;
    let packaged = Packaged::new();
    let files = Files::new();
    let program = Engines::new(&packaged, "try", TRY);
    for umask in [0, 0o22, 0o277, 0o777] {
        for name in ["a", "new"] {
            files.compare(&program, &format!("[\"{name}\", \"x\"]"), |command| {
                command.arg(files.flag()).arg(format!("--write={name}"));
                // SAFETY: only this system call runs in the child.
                unsafe {
                    command.pre_exec(move || {
                        libc::umask(umask);
                        Ok(())
                    });
                }
            });
            // What nobody may read cannot be compared, so the mode is enough.
            if name == "new" {
                let mode = fs::metadata(files.root().join(name)).unwrap().mode();
                assert_eq!(mode & 0o777, 0o600 & !umask, "{umask:o}");
            }
        }
    }
}

/// Writes that end early, and those that fail after some bytes. `WRITES` has
/// one letter for each call that writes to a file.
const WRITES: &str = r#"
#define _GNU_SOURCE
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
static int fails(int file, char *letter) {
    static size_t at;
    struct stat s;
    const char *plan = getenv("WRITES");
    if (!plan || file < 3 || fstat(file, &s) || !S_ISREG(s.st_mode)) return 0;
    if (at >= strlen(plan)) return 0;
    *letter = plan[at++];
    return 1;
}
static int error(char letter) {
    switch (letter) {
    case 'f': return ENOSPC;
    case 'q': return EDQUOT;
    case 'i': return EINTR;
    case 'e': return EIO;
    case 'p': return EPERM;
    case 'b': return EFBIG;
    case 'a': return EAGAIN;
    }
    return 0;
}
ssize_t write(int file, const void *bytes, size_t n) {
    char letter;
    if (fails(file, &letter)) {
        if (letter == '0') return 0;
        if (letter == '1') n = 1;
        else if ((errno = error(letter))) return -1;
    }
    return syscall(SYS_write, file, bytes, n);
}
int ftruncate64(int file, off64_t n) {
    char letter;
    if (fails(file, &letter) && (errno = error(letter))) return -1;
    return syscall(SYS_ftruncate, file, n);
}
int ftruncate(int file, off_t n) { return ftruncate64(file, n); }
"#;

/// The first letter is for the truncation, the others for writes.
#[test]
fn errors_of_the_system_are_those_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let library = packaged.preload("writes", WRITES);
    for (name, source) in [("try", TRY), ("stop", STOP)] {
        let program = Engines::new(&packaged, name, source);
        for (plan, expected, left) in [
            ("..", "", "abcd"),
            ("e", "Unavailable", "old a"),
            ("p", "Denied", "old a"),
            ("f", "DiskFull", "old a"),
            (".f", "DiskFull", ""),
            (".1f", "DiskFull", "a"),
            (".11q", "DiskFull", "ab"),
            (".1111", "", "abcd"),
            (".0", "NoProgress", ""),
            (".10", "NoProgress", "a"),
            (".iii1", "", "abcd"),
            (".1e", "Unavailable", "a"),
            (".b", "Unavailable", ""),
            (".1p", "Denied", "a"),
            (".a", "Denied", ""),
        ] {
            let (output, _) = files.compare(&program, "[\"a\", \"abcd\"]", |command| {
                command.arg(files.flag()).arg("--write=a");
                command.env("LD_PRELOAD", &library).env("WRITES", plan);
            });
            let shown = text(&output.stdout).to_owned() + text(&output.stderr);
            assert!(shown.contains(expected), "{plan}: {output:?}");
            assert_eq!(output.status.success(), expected.is_empty(), "{plan}");
            let contents = fs::read_to_string(files.root().join("a")).unwrap();
            assert_eq!(contents, left, "{plan}");
        }
    }
}

/// The right of a package and of a task, and where the error of a task says it
/// happened.
#[test]
fn a_missing_right_is_that_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let body = "use std.task
use std.fs
tried(unit: Unit) → String ← match fs.tryWriteText(\"a\", \"x\")
  Ok(_) → \"ok\"
  Err(e) → f\"{e}\"
stops(unit: Unit) → String ←
  _ ← fs.writeText(\"a\", \"x\")
  \"ok\"
below(unit: Unit) → String ← task.both(tried, unit ↦ 1, [\"fs.write\"]).0
main(case: Int, rest: Int) → String ←
  if case = 0 then tried(())
  else if case = 1 then stops(())
  else if case = 2 then task.both(tried, unit ↦ 1, []).0
  else if case = 3 then task.both(stops, unit ↦ 1, []).0
  else if case = 4 then task.both(tried, unit ↦ 1, [\"io.stdout\", \"fs.write\"]).0
  else if case = 5 then task.both(stops, unit ↦ 1, [\"fs.write\"]).0
  else if case = 6 then task.both(below, unit ↦ 1, [\"fs.write\"]).0
  else task.both(tried, unit ↦ 1, [\"fs.read\", \"fs.replace_atomic\"]).0
";
    let package = packaged.dir.path().join("small");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("src/main.tes"), body).unwrap();
    let head = "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"1\"\n";
    for (name, grants, writes) in [
        ("free", "", true),
        (
            "reads",
            "\n[grants]\nreads = [\"a\"]\nwrites = [\"b\"]\n",
            false,
        ),
        ("granted", "\n[grants]\nwrites = [\"b\", \"a\"]\n", true),
    ] {
        fs::write(package.join("tessera.toml"), format!("{head}{grants}")).unwrap();
        let mut program = packaged.program(name, body);
        program.source = package.join("src/main.tes");
        program.effects = true;
        let program = Engines::build(&packaged, &program);
        for case in 0..8 {
            for json in [false, true] {
                let (output, changed) =
                    files.compare(&program, &format!("[{case}, 0]"), |command| {
                        command.arg(files.flag()).args(["--write=a", "--write=b"]);
                        command.args(json.then_some("--json"));
                    });
                let right = !matches!(case, 2 | 3 | 7);
                assert_eq!(changed, writes && right, "{name} {case}: {output:?}");
                let shown = text(&output.stdout).to_owned() + text(&output.stderr);
                let denied = shown.contains("Denied");
                assert_eq!(denied, !changed, "{name} {case}: {output:?}");
            }
        }
    }
}

/// Every package with `[grants]` must grant the file, in whatever order they come.
#[test]
fn each_package_must_grant_the_file() {
    let packaged = Packaged::new();
    let files = Files::new();
    let write = |package: &str, manifest: &str, file: &str, source: &str| {
        let package = packaged.dir.path().join(package);
        fs::create_dir_all(package.join("src")).unwrap();
        let name = package.file_name().unwrap().display();
        let head = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"1\"\n");
        fs::write(package.join("tessera.toml"), head + manifest).unwrap();
        fs::write(package.join("src").join(file), source).unwrap();
        package.join("src").join(file)
    };
    let store = "use std.fs
pub put(name: String) → Result Unit IOError ← fs.tryWriteText(name, \"by store\")
";
    let grants = "\n[grants]\nwrites = [\"both\", \"store\"]\n";
    write("store", grants, "lib.tes", store);
    let body = "use store (put)
use std.fs
main(name: String, own: Bool) → Result Unit IOError ←
  if own then fs.tryWriteText(name, \"by app\") else put(name)
";
    let depends = "\n[dependencies]\nstore = { path = \"../store\" }\n";
    let grants = "\n[grants]\nwrites = [\"app\", \"both\"]\n";
    for (name, manifest, granted) in [
        ("app", format!("{depends}{grants}"), &["both"][..]),
        ("free", depends.to_owned(), &["both", "store"]),
    ] {
        let mut program = packaged.program(name, body);
        program.source = write(name, &manifest, "main.tes", body);
        let allowed = program.source.ancestors().nth(2).unwrap();
        let allowed = allowed.join("tessera.permissions.toml");
        fs::write(allowed, "[store]\nuses = [\"fs.write\"]\n").unwrap();
        program.effects = true;
        let program = Engines::build(&packaged, &program);
        for file in ["both", "store", "app"] {
            for own in [false, true] {
                let input = format!("[\"{file}\", {own}]");
                let (output, changed) = files.compare(&program, &input, |command| {
                    command.arg(files.flag());
                    command.args(["--write=both", "--write=store", "--write=app"]);
                });
                assert_eq!(
                    changed,
                    granted.contains(&file),
                    "{name} {input}: {output:?}"
                );
            }
        }
    }
}

/// Writes in turn with reads, in a file that is open, in tasks and in a release.
#[test]
fn writes_come_in_the_order_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let programs = [
        "use std.fs
main(n: Int, m: Int) → Result (Seq String) IOError ←
  _ ← fs.tryWriteText(\"new\", \"one\")?
  a ← fs.tryReadText(\"new\")?
  _ ← fs.tryWriteText(\"new\", f\"{a} two\")?
  b ← fs.tryReadText(\"new\")?
  _ ← fs.tryWriteText(\"new\", \"\")?
  c ← fs.tryReadText(\"new\")?
  _ ← fs.tryWriteText(\"a\", b)?
  Ok([a, b, c])
",
        "use std.fs
both(f) ←
  a ← fs.readUpTo(2, f)?
  _ ← fs.tryWriteText(\"a\", \"changed\")?
  b ← fs.readUpTo(9, f)?
  Ok(length(a) × 100 + length(b))
main(n: Int, m: Int) → Result Int IOError ← fs.withFile(\"a\", ReadOnly, both)
",
        "use std.fs
use std.task
use std.seq (range)
use std.math (remainder)
one(i: Int) → Result Unit IOError ← fs.tryWriteText(if remainder(i, 2) = 0 then \"new\" else \"a\", f\"{i}\")
main(n: Int, m: Int) → Seq Bool ← map(isOk, task.mapConcurrent(3, one, range(0, 20), [\"fs.write\"]))
",
        "use std.fs
use std.task
work(n: Int) → Int ←
  _ ← fs.writeText(\"no/new\", \"x\")
  n
main(n: Int, m: Int) → Int ← task.bracket(n, work, (n, o) ↦ fs.writeText(\"new\", \"released\"))
",
    ];
    for (n, source) in programs.iter().enumerate() {
        let program = Engines::new(&packaged, &format!("order{n}"), source);
        for json in [false, true] {
            let (output, changed) = files.compare(&program, "[1, 2]", |command| {
                command.arg(files.flag());
                command.args(["--write=new", "--write=a", "--write=no/new"]);
                command.args(["--read=new", "--read=a"]);
                command.args(json.then_some("--json"));
            });
            assert!(changed, "{n}: {output:?}");
            assert_eq!(output.status.success(), n != 3, "{n}: {output:?}");
        }
    }
}

/// The system calls on the directory, in order, for a file that is there, a new
/// one and one that is refused after it was opened.
#[test]
fn system_calls_are_those_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let program = Engines::new(&packaged, "try", TRY);
    let root = files.root().to_str().unwrap().to_owned();
    for (name, truncates) in [("a", true), ("new", true), ("hard", false), ("fifo", false)] {
        files.reset();
        let input = files.parent.path().join("input");
        fs::write(&input, format!("[\"{name}\", \"{}\"]", "x".repeat(100_000))).unwrap();
        let mut expected: Option<Vec<String>> = None;
        for (engine, command) in program.commands() {
            files.reset();
            let log = files.parent.path().join("trace");
            let mut traced = Command::new("/usr/bin/strace");
            traced.args(["-f", "-qq", "-y", "-s", "8", "-o"]).arg(&log);
            traced.args([
                "-e",
                "trace=openat2,openat,write,ftruncate,fsync,fdatasync,close",
            ]);
            traced.arg(command.get_program()).args(command.get_args());
            traced
                .arg(&input)
                .arg(files.flag())
                .arg(format!("--write={name}"));
            let output = packaged::call(&mut traced, "");
            let log = fs::read_to_string(&log).unwrap();
            let calls = log.lines().filter(|line| line.contains(&root));
            // Without the process, and descriptors by the name of their file.
            let calls: Vec<String> = calls
                .map(|line| {
                    let line = line.split_once(' ').unwrap().1.trim_start();
                    let mut plain = String::new();
                    for part in line.split_inclusive('<') {
                        let end = part
                            .trim_end_matches('<')
                            .trim_end_matches(char::is_numeric);
                        plain += if part.ends_with('<') { end } else { part };
                    }
                    plain
                })
                .collect();
            let count = |call: &str| calls.iter().filter(|c| c.starts_with(call)).count();
            assert_eq!(
                count("ftruncate"),
                usize::from(truncates),
                "{engine} {name}: {output:?}"
            );
            assert_eq!(count("fsync") + count("fdatasync"), 0);
            let expected = expected.get_or_insert_with(|| calls.clone());
            assert_eq!(&calls, expected, "{engine} {name}");
        }
    }
}

/// Whatever allocation is refused, the program ends with a report or by itself.
#[test]
fn a_refused_allocation_is_reported() {
    let packaged = Packaged::new();
    let files = Files::new();
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let source = "use std.fs
use std.io (printOrFail)
use std.path (fromText)
main() → String ←
  _ ← printOrFail(\"armed\")
  match fs.tryWriteText(fromText(\"a\"), \"new\")
    Ok(_) → \"written\"
    Err(e) → f\"{e}\"
";
    let program = Engines::new(&packaged, "refused", source);
    for (backend, binary) in &program.builds {
        let mut written = 0;
        for refused in 0..30 {
            files.reset();
            let output = Command::new(binary)
                .args(["--stdout", "--write=a"])
                .arg(files.flag())
                .env("LD_PRELOAD", &library)
                .env("REFUSE", refused.to_string())
                .output()
                .unwrap();
            match output.status.code() {
                // The runtime itself needed this memory.
                None => {}
                Some(0) if text(&output.stdout).contains("written") => written += 1,
                Some(1) if !output.stderr.is_empty() => {}
                _ => panic!("{backend} {refused}: {output:?}"),
            }
        }
        assert!(written > 0, "{backend}");
    }
}

/// Writing many times keeps no memory and no descriptor, written or not.
#[test]
fn what_is_written_is_released() {
    let packaged = Packaged::new();
    let files = Files::new();
    let source = "use std.fs
use std.seq (range)
use std.text (joinWith)
one(name, text) ← if isOk(fs.tryWriteText(name, text)) then 1 else 10
turn(total, i) ←
  text ← joinWith(\"\", map(k ↦ \"0123456789\", range(0, 5000)))
  total + one(\"a\", text) + one(\"hard\", text) + one(\"b/no\", text)
main(n: Int) → Int ← fold(turn, 0, range(0, n))
";
    let program = Engines::new(&packaged, "many", source);
    let input = packaged.dir.path().join("turns");
    fs::write(&input, "2000").unwrap();
    for (backend, binary) in &program.builds {
        files.reset();
        let mut command = Command::new("/bin/sh");
        let limits = "ulimit -v 65536 && ulimit -n 32 && exec \"$0\" \"$@\"";
        command.args(["-c", limits]).arg(binary).arg(&input);
        command.arg(files.flag());
        command.args(["--write=a", "--write=hard", "--write=b/no"]);
        let output = command.output().unwrap();
        let shown = text(&output.stdout);
        assert_eq!(shown, "⟨result: 42000⟩\n", "{backend}: {output:?}");
    }
}

/// `rename` between a String and a String, with and without an error as a
/// value, and between each other pair of a String and a Path.
fn renames(packaged: &Packaged) -> Vec<Engines> {
    let program = |(name, call): (&str, &str)| {
        let result = if name == "stop" {
            "Unit"
        } else {
            "Result Unit IOError"
        };
        let source = format!(
            "use std.fs\nuse std.path (fromText)\nmain(from: String, to: String) → {result} ← {call}\n"
        );
        Engines::new(packaged, name, &source)
    };
    let programs = [
        ("try", "fs.tryRename(from, to)"),
        ("stop", "fs.rename(from, to)"),
        ("paths", "fs.tryRename(fromText(from), fromText(to))"),
        ("first", "fs.tryRename(fromText(from), to)"),
        ("second", "fs.tryRename(from, fromText(to))"),
    ];
    programs.into_iter().map(program).collect()
}

/// `changes` says whether the directory is another one then.
#[test]
fn renames_are_those_of_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let programs = renames(&packaged);
    for (from, to, changes) in [
        ("a", "new", true),
        ("a", "ro", true),
        ("a", ".7317-x", true),
        (".7317-x", "new", true),
        ("a", "link", true),
        ("a", "escape", true),
        ("a", "hard", true),
        ("a", "fifo", true),
        ("link", "new", true),
        ("dangling", "a", true),
        ("way", "new", true),
        ("fifo", "new", true),
        ("dir", "new", true),
        ("hard", "new", true),
        ("empty", "dir", false),
        ("dir", "empty", true),
        ("a", "a", false),
        ("dir", "dir", false),
        ("b", "hard", false),
        ("a", "dir", false),
        ("a", "way", true),
        ("dir", "a", false),
        ("no", "new", false),
        ("no", "a", false),
        ("a", "dir/new", false),
        ("dir/in", "new", false),
        ("a", "no/new", false),
        ("a", "../outside", false),
        ("../outside", "new", false),
        ("a", ".", false),
        ("..", "new", false),
        ("/a", "new", false),
    ] {
        for (at, program) in programs.iter().enumerate() {
            // The text form of a name does not change the report.
            for json in [false, true].into_iter().take(if at < 2 { 2 } else { 1 }) {
                let input = format!("[{from:?}, {to:?}]");
                let (output, changed) = files.compare(program, &input, |command| {
                    fs::create_dir(files.root().join("empty")).unwrap();
                    command.arg(files.flag()).arg(format!("--write={from}"));
                    command.args((from != to).then(|| format!("--write={to}")));
                    command.args(json.then_some("--json"));
                });
                // The directory `empty` is not among the files before.
                let expected: Vec<_> = {
                    files.reset();
                    fs::create_dir(files.root().join("empty")).unwrap();
                    files.state()
                };
                assert!(changed);
                let after = files.after.borrow().clone();
                assert_eq!(after != expected, changes, "{from} {to} {at}: {output:?}");
                let shown = text(&output.stdout).to_owned() + text(&output.stderr);
                let stopped =
                    shown.contains("rename: ") || shown.contains("\"operation\":\"rename\"");
                assert_eq!(stopped, at == 1 && !output.status.success(), "{shown}");
            }
        }
    }
}

/// Each of the two names needs the grant of the launch and of the package, and a
/// task the right `fs.rename`.
#[test]
fn both_names_of_a_rename_need_each_right() {
    let packaged = Packaged::new();
    let files = Files::new();
    let programs = renames(&packaged);
    for (from, to, flags, changes) in [
        ("a", "new", &["--write=a", "--write=new"][..], true),
        ("a", "new", &["--write=a"], false),
        ("a", "new", &["--write=new"], false),
        ("a", "new", &["--read=a", "--read=new"], false),
        ("a", "new", &["--read=a", "--write=new"], false),
        ("a", "new", &[], false),
        ("a", "\\u00006e6577", &["--write=a", "--write=new"], false),
        ("\\u000061", "new", &["--write=a", "--write=new"], false),
        ("a", "", &["--write=a"], false),
    ] {
        for (at, program) in programs.iter().enumerate() {
            for json in [false, true].into_iter().take(if at < 2 { 2 } else { 1 }) {
                let input = format!("[\"{from}\", \"{to}\"]");
                let (output, changed) = files.compare(program, &input, |command| {
                    command.arg(files.flag()).args(flags);
                    command.args(json.then_some("--json"));
                });
                assert_eq!(changed, changes, "{from} {to} {flags:?}: {output:?}");
            }
        }
    }
    let output = programs[0].compare(&["/dev/null"], b"");
    assert!(text(&output.stderr).contains("no provider bound for fs.rename"));

    let body = "use std.task
use std.fs
tried(unit: Unit) → String ← match fs.tryRename(\"a\", \"new\")
  Ok(_) → \"ok\"
  Err(e) → f\"{e}\"
stops(unit: Unit) → String ←
  _ ← fs.rename(\"a\", \"new\")
  \"ok\"
main(case: Int, rest: Int) → String ←
  if case = 0 then tried(())
  else if case = 1 then stops(())
  else if case = 2 then task.both(tried, unit ↦ 1, [\"fs.rename\"]).0
  else if case = 3 then task.both(stops, unit ↦ 1, [\"fs.rename\"]).0
  else if case = 4 then task.both(tried, unit ↦ 1, [\"fs.write\"]).0
  else task.both(stops, unit ↦ 1, [\"fs.write\", \"fs.replace_atomic\"]).0
";
    let package = packaged.dir.path().join("small");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("src/main.tes"), body).unwrap();
    let head = "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"1\"\n";
    for (name, grants, granted) in [
        ("free", "", true),
        (
            "from",
            "\n[grants]\nwrites = [\"a\"]\nreads = [\"new\"]\n",
            false,
        ),
        ("to", "\n[grants]\nwrites = [\"new\"]\n", false),
        ("each", "\n[grants]\nwrites = [\"new\", \"a\"]\n", true),
    ] {
        fs::write(package.join("tessera.toml"), format!("{head}{grants}")).unwrap();
        let mut program = packaged.program(name, body);
        program.source = package.join("src/main.tes");
        program.effects = true;
        let program = Engines::build(&packaged, &program);
        for case in 0..6 {
            for json in [false, true] {
                let input = format!("[{case}, 0]");
                let (output, changed) = files.compare(&program, &input, |command| {
                    command.arg(files.flag()).args(["--write=a", "--write=new"]);
                    command.args(json.then_some("--json"));
                });
                assert_eq!(changed, granted && case < 4, "{name} {case}: {output:?}");
                let shown = text(&output.stdout).to_owned() + text(&output.stderr);
                assert_eq!(shown.contains("Denied"), !changed, "{name} {case}: {shown}");
            }
        }
    }
}

/// Names that are not UTF-8, and those of unfinished replacements.
#[test]
fn odd_names_are_renamed_as_in_run() {
    let packaged = Packaged::new();
    let files = Files::new();
    let source = "use std.fs
use std.cli (args)
use std.path (fromNative)
main(kept: String) → Result Unit IOError ←
  words ← args()?
  if kept = \"never\" then REPLACE else fs.tryRename(fromNative(words[0]), fromNative(words[1]))
";
    for (name, instead) in [
        ("plain", "Ok(())"),
        ("beside", "fs.replaceFileAtomic(\"b\", encodeUtf8(kept))"),
    ] {
        let program = Engines::new(&packaged, name, &source.replace("REPLACE", instead));
        for (from, to) in [
            (&b"a"[..], &b"odd\xff\xfe"[..]),
            (b"a", b"\xed\xa0\x80"),
            (b"a", b".7317-new"),
            (b".7317-x", b"new"),
            (b"no\xff", b"new"),
        ] {
            let (output, changed) = files.compare(&program, "[\"x\"]", |command| {
                command.arg("--args").arg(files.flag());
                for name in [from, to] {
                    let mut grant = OsString::from("--write=");
                    grant.push(OsStr::from_bytes(name));
                    command.arg(grant);
                }
                command.arg("--").args([from, to].map(OsStr::from_bytes));
            });
            let staging = [from, to].iter().any(|name| name.starts_with(b".7317-"));
            let changes = from != b"no\xff" && !(staging && name == "beside");
            assert_eq!(changed, changes, "{name} {from:?} {to:?}: {output:?}");
        }
    }
}

/// Renames and writes in turn, also in tasks, many times and with few
/// descriptors.
#[test]
fn renames_and_writes_take_turns() {
    let packaged = Packaged::new();
    let files = Files::new();
    let source = "use std.fs
use std.task
use std.seq (range)
turn(total, i) ←
  _ ← fs.writeText(\"new\", f\"{i}\")
  _ ← fs.rename(\"new\", \"a\")
  text ← fs.readText(\"a\", 9)
  total + length(text) + (if isOk(fs.tryRename(\"new\", \"a\")) then 1000000 else 0)
work(n: Int) → Int ← fold(turn, 0, range(0, n))
main(n: Int, m: Int) → Int ← task.both(unit ↦ work(n), unit ↦ m, [\"fs.write\", \"fs.rename\", \"fs.read\"]).0
";
    let program = Engines::new(&packaged, "turns", source);
    let (output, changed) = files.compare(&program, "[2000, 1]", |command| {
        command.arg(files.flag());
        command.args(["--write=a", "--write=new", "--read=a"]);
    });
    assert!(changed && output.status.success(), "{output:?}");
    assert_eq!(text(&output.stdout), "⟨result: 6890⟩\n");
}
