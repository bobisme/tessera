//! `tessera run --write=NAME`. Every test writes only inside its own
//! directory under the build's target directory.
#![cfg(target_os = "linux")]
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::{ffi::OsStrExt, ffi::OsStringExt, fs::PermissionsExt, fs::symlink},
    path::Path,
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;
use tessera::modules::DirectoryProvider;

const REPLACE: &str = "use std.cli as cli
use std.fs as fs
use std.io (printOrFail)
use std.path (fromNative)

main() : () → Result Unit IOError ←
  words ← cli.args()?
  _ ← printOrFail(\"before\")
  fs.replaceFileAtomic(fromNative(words[0]), encodeUtf8(\"new\"))
";
const WRITE: &str = "use std.fs as fs

main(name) : String → Result Unit IOError ← fs.tryWriteText(name, \"new\")
";
const RENAME: &str = "use std.fs as fs

main(from, to) : String × String → Result Unit IOError ← fs.tryRename(from, to)
";
/// Reads first and replaces only if asked to.
const READ: &str = "use std.fs as fs

main(name, write) : String × Bool → Result Bytes IOError ←
  bytes ← fs.tryReadBytes(name, 100)?
  _ ← if write then fs.replaceFileAtomic(name, bytes)? else ()
  Ok(bytes)
";

struct Fixture {
    directory: TempDir,
}

impl Fixture {
    /// A root with `file` (mode 0644) in it, next to the program.
    /// `None` if this file system does not support the operation.
    fn new(program: &str) -> Option<Self> {
        let directory = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        fs::write(directory.path().join("main.tes"), program).unwrap();
        let root = directory.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("file"), "old").unwrap();
        fs::set_permissions(root.join("file"), fs::Permissions::from_mode(0o644)).unwrap();
        match DirectoryProvider::open_root(&root)
            .and_then(DirectoryProvider::with_atomic_replacement)
        {
            Ok(_) => Some(Self { directory }),
            Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
                eprintln!("atomic replacement unavailable: {error}");
                None
            }
            Err(error) => panic!("{error}"),
        }
    }

    fn root(&self) -> std::path::PathBuf {
        self.directory.path().join("root")
    }

    fn run_in(&self, root: Option<&Path>, input: &str, flags: &[&OsStr]) -> Output {
        let json = self.directory.path().join("input.json");
        fs::write(&json, input).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command
            .arg("run")
            .arg(self.directory.path().join("main.tes"))
            .arg(json);
        if let Some(root) = root {
            let mut flag = OsString::from("--fs-root=");
            flag.push(root);
            command.arg(flag);
        }
        command
            .arg("--json")
            .args(flags)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn run(&self, input: &str, flags: &[&str]) -> Output {
        let flags = flags.iter().map(OsStr::new).collect::<Vec<_>>();
        self.run_in(Some(&self.root()), input, &flags)
    }

    /// Replace `name` with the program `REPLACE`.
    fn replace(&self, name: &OsStr, grants: &[&OsStr]) -> Output {
        let mut flags = grants.to_vec();
        flags.extend(["--args", "--stdout", "--"].map(OsStr::new));
        flags.push(name);
        self.run_in(Some(&self.root()), "", &flags)
    }

    /// Every name in the root with its contents, sorted.
    fn files(&self) -> Vec<(OsString, Vec<u8>)> {
        let mut files = fs::read_dir(self.root())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| !path.is_dir())
            .map(|path| (path.file_name().unwrap().into(), fs::read(&path).unwrap()))
            .collect::<Vec<_>>();
        files.sort();
        files
    }

    fn holds(&self, expected: &[(&str, &str)]) {
        let expected = expected
            .iter()
            .map(|(name, text)| (OsString::from(name), text.as_bytes().to_vec()))
            .collect::<Vec<_>>();
        assert_eq!(self.files(), expected);
    }
}

fn message(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let error: serde_json::Value =
        serde_json::from_slice(&output.stderr).unwrap_or_else(|_| panic!("{output:?}"));
    error["message"].as_str().unwrap().to_owned()
}

fn succeeds(output: &Output, expected: &str) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    assert!(output.stderr.is_empty(), "{output:?}");
}

const DENIED: &str = "entry returned Err(Denied)";

#[test]
fn a_write_grant_needs_a_root_a_name_and_no_duplicate() {
    let Some(fixture) = Fixture::new(WRITE) else {
        return;
    };
    let input = r#"["file"]"#;
    let without_root = |flags: &[&OsStr]| message(&fixture.run_in(None, input, flags));
    assert_eq!(
        without_root(&["--write=file"].map(OsStr::new)),
        "--write=NAME requires --fs-root=DIR"
    );
    assert_eq!(without_root(&[]), "no provider bound for fs.write");
    assert_eq!(
        message(&fixture.run(input, &["--write="])),
        "--write=NAME requires an exact file name"
    );
    assert_eq!(
        message(&fixture.run(input, &["--write=file", "--write=file"])),
        "duplicate write grant \"file\""
    );
    fixture.holds(&[("file", "old")]);
}

#[test]
fn replacement_needs_the_exact_name() {
    let Some(fixture) = Fixture::new(REPLACE) else {
        return;
    };
    fs::create_dir(fixture.root().join("sub")).unwrap();
    for (name, grant) in [
        ("file", None),
        ("file", Some("--read=file")),
        ("file", Some("--write=fil")),
        ("file", Some("--write=./file")),
        ("./file", Some("--write=file")),
        ("./file", Some("--write=./file")),
        ("sub/file", Some("--write=sub/file")),
        ("../main.tes", Some("--write=../main.tes")),
        (".7317-x", Some("--write=.7317-x")),
        ("sub", Some("--write=sub")),
    ] {
        let grants = grant.iter().map(OsStr::new).collect::<Vec<_>>();
        let output = fixture.replace(OsStr::new(name), &grants);
        // The denial is a value: what the program did before it stays done.
        assert_eq!(output.stdout, b"before\n", "{name} {grant:?}");
        assert_eq!(message(&output), DENIED, "{name} {grant:?}");
        fixture.holds(&[("file", "old")]);
    }
}

#[test]
fn replacement_installs_a_new_private_file() {
    let Some(fixture) = Fixture::new(REPLACE) else {
        return;
    };
    let done = "before\n⟨result: Ok(())⟩\n";
    let grant = OsStr::new("--write=file");
    succeeds(&fixture.replace(OsStr::new("file"), &[grant]), done);
    fixture.holds(&[("file", "new")]);
    let mode = fs::metadata(fixture.root().join("file"))
        .unwrap()
        .permissions();
    // 0600 less the umask, whatever the old file had.
    assert_eq!(mode.mode() & 0o177, 0);

    let native = OsStr::from_bytes(b"data-\xff");
    let grant = OsString::from_vec(b"--write=data-\xff".to_vec());
    let similar = fixture.replace(OsStr::new("data-\u{fffd}"), &[&grant]);
    assert_eq!(message(&similar), DENIED);
    succeeds(&fixture.replace(native, &[&grant]), done);
    assert_eq!(fs::read(fixture.root().join(native)).unwrap(), b"new");

    fs::write(fixture.root().join("target"), "target").unwrap();
    symlink("target", fixture.root().join("link")).unwrap();
    let grant = OsStr::new("--write=link");
    succeeds(&fixture.replace(OsStr::new("link"), &[grant]), done);
    let link = fixture.root().join("link");
    assert!(fs::symlink_metadata(&link).unwrap().is_file());
    assert_eq!(fs::read(link).unwrap(), b"new");
    assert_eq!(fs::read(fixture.root().join("target")).unwrap(), b"target");
}

#[test]
fn a_write_grant_covers_write_text_and_both_ends_of_a_rename() {
    let Some(fixture) = Fixture::new(WRITE) else {
        return;
    };
    let input = r#"["file"]"#;
    for flags in [&[][..], &["--read=file"], &["--write=other"]] {
        assert_eq!(message(&fixture.run(input, flags)), DENIED);
        fixture.holds(&[("file", "old")]);
    }
    succeeds(&fixture.run(input, &["--write=file"]), "⟨result: Ok(())⟩\n");
    fixture.holds(&[("file", "new")]);

    let Some(fixture) = Fixture::new(RENAME) else {
        return;
    };
    let input = r#"["file","moved"]"#;
    for flags in [
        &[][..],
        &["--write=file"],
        &["--write=moved"],
        &["--read=file", "--write=moved"],
    ] {
        assert_eq!(message(&fixture.run(input, flags)), DENIED, "{flags:?}");
        fixture.holds(&[("file", "old")]);
    }
    succeeds(
        &fixture.run(input, &["--write=file", "--write=moved"]),
        "⟨result: Ok(())⟩\n",
    );
    fixture.holds(&[("moved", "old")]);
}

#[test]
fn staging_names_are_reserved_before_the_first_replacement() {
    let Some(fixture) = Fixture::new(READ) else {
        return;
    };
    fs::write(fixture.root().join(".7317-x"), "staged").unwrap();
    let grants = ["--read=.7317-x", "--write=.7317-x"];
    let output = fixture.run(r#"[".7317-x",false]"#, &grants);
    assert_eq!(message(&output), DENIED);
    // The same read in a program that replaces nothing is an ordinary one.
    fs::write(
        fixture.directory.path().join("main.tes"),
        "use std.fs as fs\n\nmain(name) : String → Result Bytes IOError ← fs.tryReadBytes(name, 100)\n",
    )
    .unwrap();
    succeeds(
        &fixture.run(r#"[".7317-x"]"#, &grants[..1]),
        "⟨result: Ok([115, 116, 97, 103, 101, 100])⟩\n",
    );
}

#[test]
fn a_file_system_without_atomic_replacement_is_unavailable() {
    let Some(fixture) = Fixture::new(REPLACE) else {
        return;
    };
    // Memory-backed on ordinary Linux hosts. Other hosts skip the test.
    let Ok(memory) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let provider = DirectoryProvider::open_root(memory.path());
    if provider
        .and_then(DirectoryProvider::with_atomic_replacement)
        .is_ok()
    {
        return;
    }
    fs::write(memory.path().join("file"), "old").unwrap();
    let flags = ["--write=file", "--args", "--stdout", "--", "file"].map(OsStr::new);
    let output = fixture.run_in(Some(memory.path()), "", &flags);
    assert_eq!(output.stdout, b"before\n");
    assert_eq!(message(&output), "entry returned Err(Unavailable)");
    assert_eq!(fs::read(memory.path().join("file")).unwrap(), b"old");
    assert_eq!(fs::read_dir(memory.path()).unwrap().count(), 1);
}

#[test]
fn the_persistent_store_runs_under_the_interpreter() {
    let store = include_str!("../examples/persistent-store.tes");
    let Some(fixture) = Fixture::new(store) else {
        return;
    };
    let text = r#"{"x":"1"}"#;
    fs::write(fixture.root().join("file"), text).unwrap();
    let put = r#"["put","file","x","2"]"#;
    assert_eq!(
        message(&fixture.run(put, &["--read=file"])),
        "entry returned Err(Replace(Denied))"
    );
    assert_eq!(
        message(&fixture.run(put, &["--write=file"])),
        "entry returned Err(Read(Denied))"
    );
    fixture.holds(&[("file", text)]);
    succeeds(
        &fixture.run(put, &["--read=file", "--write=file"]),
        "⟨result: Ok(Saved())⟩\n",
    );
    fixture.holds(&[("file", r#"{"x":"2"}"#)]);
    succeeds(
        &fixture.run(r#"["get","file","x",""]"#, &["--read=file"]),
        "⟨result: Ok(Found(\"2\"))⟩\n",
    );
}
