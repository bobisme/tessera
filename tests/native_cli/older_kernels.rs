//! File access on kernels before 7.2: every way to run a program finds the
//! same as on this kernel, and refuses where it cannot keep its promise.
use super::{
    older_kernel::OlderKernel,
    task_effects::{limited, text},
    *,
};
use rustix::fs::{CWD, FileType, Mode, mknodat};
use std::os::unix::{fs::PermissionsExt, net::UnixListener};

const READ: &str = "use std.fs (tryReadText)
main(name: String) → String ←
  match tryReadText(name, 100)
    Ok(text) → text
    Err(error) → f\"{error}\"
";
const REPLACE: &str = "use std.fs (replaceFileAtomic)
main(name: String) → String ←
  match replaceFileAtomic(name, encodeUtf8(\"new\"))
    Ok(_) → \"replaced\"
    Err(error) → f\"{error}\"
";

/// Each kind of name, and what a read finds.
const KINDS: &[(&str, &str)] = &[
    ("file", "old"),
    ("empty", ""),
    ("sub/file", "inner"),
    ("absent", "NotFound"),
    ("sub/absent", "NotFound"),
    ("none/file", "NotFound"),
    ("locked", "Denied"),
    ("write-only", "Denied"),
    ("hard", "Denied"),
    ("link", "Denied"),
    ("dangling", "Denied"),
    ("sub-link/file", "Denied"),
    ("sub", "Denied"),
    ("file/x", "Denied"),
    ("fifo", "Denied"),
    ("socket", "Denied"),
    ("../outside", "Denied"),
    ("sub/../file", "Denied"),
];

fn populate(root: &Path) {
    fs::create_dir_all(root.join("sub")).unwrap();
    for (name, contents) in [
        ("file", "old"),
        ("empty", ""),
        ("sub/file", "inner"),
        ("locked", "locked"),
        ("write-only", "write-only"),
        ("hard", "hard"),
    ] {
        fs::write(root.join(name), contents).unwrap();
    }
    for (name, mode) in [("locked", 0), ("write-only", 0o200)] {
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap();
    }
    fs::hard_link(root.join("hard"), root.join("other")).unwrap();
    symlink("file", root.join("link")).unwrap();
    symlink("nowhere", root.join("dangling")).unwrap();
    symlink("sub", root.join("sub-link")).unwrap();
    let mode = Mode::RUSR | Mode::WUSR;
    mknodat(CWD, root.join("fifo"), FileType::Fifo, mode, 0).unwrap();
    UnixListener::bind(root.join("socket")).unwrap();
}

/// `run`, a packaged build and a stock one if [`rust_backend::asked`] has it, each
/// named and as a command line.
fn ways(root: &Path, source: &Path, packaged: Command) -> Vec<(&'static str, Vec<PathBuf>)> {
    let name = source.file_stem().unwrap().to_str().unwrap();
    let mut packaged = packaged;
    success(&packaged.arg("--native-effects").output().unwrap());
    let mut ways = vec![
        ("run", vec![TESSERA.into(), "run".into(), source.into()]),
        ("packaged", vec![root.join(name)]),
    ];
    if let Some(rust) = rust_backend::asked() {
        let stock = root.join(format!("{name}-stock"));
        let mut build = Command::new(TESSERA);
        build.args(["build", "--backend", rust]).arg(source);
        success(&build.arg("-o").arg(&stock).output().unwrap());
        ways.push(("stock", vec![stock]));
    }
    ways
}

fn finish(mut command: Command, line: &[PathBuf], root: &Path, name: &str) -> Output {
    command.args(line);
    let mut flag = std::ffi::OsString::from("--fs-root=");
    flag.push(root);
    command.arg(flag);
    command.args(["--json", &format!("--read={name}")]);
    if line.iter().any(|word| word.ends_with("replace.tes"))
        || line[0].to_str().unwrap().contains("replace")
    {
        command.arg(format!("--write={name}"));
    }
    call(
        &mut command,
        Path::new("/usr/bin:/bin"),
        &format!("[{}]", quoted(name)),
    )
}

pub(super) fn verify(build: impl Fn(&Path, &Path) -> Command) {
    let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let root = directory.path();
    let older = OlderKernel::new(root);
    let files = root.join("files");
    populate(&files);

    let source = root.join("read.tes");
    fs::write(&source, READ).unwrap();
    let fake = root.join("fake");
    for kind in ["links", "plain"] {
        let descriptors = fake.join(kind).join("self/fd");
        fs::create_dir_all(&descriptors).unwrap();
        for number in 0..32 {
            let name = descriptors.join(number.to_string());
            if kind == "links" {
                symlink(&files, name).unwrap();
            } else {
                fs::write(name, "fake").unwrap();
            }
        }
    }
    let ways_to_read = ways(root, &source, build(&source, &root.join("read")));
    for (way, line) in &ways_to_read {
        for (name, found) in KINDS {
            for (kernel, command) in [
                ("this", limited(Path::new("env"))),
                ("older", older_limited(&older)),
            ] {
                let output = finish(command, line, &files, name);
                success(&output);
                let expected = format!("⟨result: {}⟩\n", quoted(found));
                assert_eq!(text(&output), expected, "{way}, {kernel} kernel: {name}");
            }
        }

        // Asked once, and never again after the refusal.
        let log = root.join("trace");
        let mut command = older.command("/usr/bin/strace");
        command.args(["-f", "-qq", "-e", "trace=openat2,openat", "-o"]);
        success(&finish(with(command, &log), line, &files, "file"));
        let log = fs::read_to_string(&log).expect("this test requires strace");
        let calls: Vec<_> = log.lines().filter(|l| l.contains("openat2(")).collect();
        // strace before 7.2 shows the flag as a number.
        let flagged =
            |call: &&&str| call.contains("OPENAT2_REGULAR") || call.contains("0x100000000");
        assert_eq!(calls.iter().filter(flagged).count(), 1, "{way}: {calls:#?}");
        assert!(calls[0].contains("EINVAL"), "{way}: {calls:#?}");
        assert!(calls.len() > 2, "{way}: {calls:#?}");

        // No openat2, an unexpected answer, and no procfs.
        let refused = |output: Output, reason: &str| {
            assert!(!output.status.success(), "{way}: {output:?}");
            assert!(output.stdout.is_empty(), "{way}: {output:?}");
            let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
            let message = error["message"].as_str().unwrap();
            assert!(message.ends_with(reason), "{way}: {message}");
        };
        for (answer, reason) in [
            ("--none", "file access needs Linux 5.6 or newer (openat2)"),
            (
                "--denied",
                "file access needs openat2, which failed: Operation not permitted (os error 1)",
            ),
        ] {
            let command = older.answering(answer, "/usr/bin/env");
            refused(finish(command, line, &files, "file"), reason);
        }
        // An empty /proc; an ordinary directory whose links lead to the right
        // place; and procfs whose descriptors lead elsewhere.
        for proc in [
            "mount -t tmpfs none /proc",
            "mount --bind \"$0/links\" /proc",
            "mount --bind \"$0/plain/self/fd\" /proc/$$/fd",
        ] {
            let script = format!("{proc} && exec \"$@\"");
            let hidden = |mut command: Command| {
                command.args(["-rm", "sh", "-c", &script]).arg(&fake);
                command
            };
            let can = hidden(Command::new("unshare")).arg("true").output();
            if !can.is_ok_and(|output| output.status.success()) {
                eprintln!("this host does not allow {proc}: not tested");
                continue;
            }
            refused(
                finish(
                    hidden(older.command("/usr/bin/unshare")),
                    line,
                    &files,
                    "file",
                ),
                "file access needs procfs at /proc on Linux before 7.2",
            );
        }
    }

    // A replacement does not look at the old file, so that a link or a hard
    // link is replaced itself. Compare the names left behind.
    let source = root.join("replace.tes");
    fs::write(&source, REPLACE).unwrap();
    for (way, line) in ways(root, &source, build(&source, &root.join("replace"))) {
        for (name, _) in KINDS {
            let mut results = [limited(Path::new("env")), older_limited(&older)]
                .into_iter()
                .map(|command| {
                    let files = tempfile::tempdir_in(root).unwrap();
                    populate(files.path());
                    let output = finish(command, &line, files.path(), name);
                    let path = files.path().join(name);
                    let kind = fs::symlink_metadata(&path).ok();
                    let kind = kind.map(|kind| (kind.is_file(), kind.permissions().mode()));
                    (output, kind, fs::read(files.path().join("file")).unwrap())
                });
            let expected = results.next().unwrap();
            success(&expected.0);
            assert_eq!(results.next().unwrap(), expected, "{way}: {name}");
        }
    }
}

fn with(mut command: Command, log: &Path) -> Command {
    command.arg(log);
    command
}

/// The time limit is outside, because the wrapper ends its program itself.
fn older_limited(older: &OlderKernel) -> Command {
    let wrapped = older.command("env");
    let mut command = limited(Path::new(wrapped.get_program()));
    command.args(wrapped.get_args());
    command
}
