//! The Rust part of a test program, compiled once. A test that runs many Tessera
//! programs with the same Rust code around them only links each one (bn-1n0v4).
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

/// What the Rust part calls. `link` makes it the entry of the program.
pub(super) const ENTRY: &str = "tessera_fixture_entry";

/// Link the object of a program with `source`, a Rust file that has a `main` and
/// declares `ENTRY`. The name of its entry is `entry`.
pub(super) fn link(source: &str, object: &Path, entry: &str, program: &Path) {
    let library = library(source);
    run(Command::new("cc")
        .arg("-o")
        .arg(program)
        .arg(object)
        .arg(library)
        .arg(format!("-Wl,--defsym={ENTRY}={entry}"))
        .args(["-lgcc_s", "-lpthread", "-lm", "-ldl", "-lc"]));
}

pub(super) fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}\n{error}");
    String::from_utf8(output.stdout).unwrap()
}

/// The library of `source`. Test processes share it, and it is made again if one
/// of the files that it was made from has other contents now.
fn library(source: &str) -> PathBuf {
    let rustc = run(Command::new("rustc").arg("-vV"));
    let key = blake3::hash(format!("{rustc}{source}").as_bytes()).to_hex();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/test-fixtures")
        .join(&key[..16]);
    fs::create_dir_all(&folder).unwrap();
    let lock = fs::File::create(folder.join("lock")).unwrap();
    lock.lock().unwrap();
    let (library, list) = (folder.join("libfixture.a"), folder.join("sources"));
    if library.exists() && fs::read_to_string(&list).is_ok_and(|list| unchanged(&list)) {
        return library;
    }
    // Without a list, the library counts as old.
    let _ = fs::remove_file(&list);
    let begin = SystemTime::now();
    let code = format!(
        "{source}\n#[unsafe(export_name = \"main\")]\nextern \"C\" fn start() -> i32 {{\n    main();\n    0\n}}\n"
    );
    fs::write(folder.join("fixture.rs"), code).unwrap();
    run(Command::new("rustc").current_dir(&folder).args([
        "--edition=2024",
        "-Copt-level=2",
        "--cfg",
        "test",
        "-Cpanic=abort",
        "--crate-type=staticlib",
        "--emit=dep-info=fixture.d,link=new.a",
        "fixture.rs",
    ]));
    // Another process may be linking the old one, which stays whole this way.
    fs::rename(folder.join("new.a"), &library).unwrap();
    let mut listed = String::new();
    for file in fs::read_to_string(folder.join("fixture.d"))
        .unwrap()
        .lines()
    {
        // Each file has a line of its own, without what it depends on.
        let Some(file) = file.strip_suffix(':') else {
            continue;
        };
        let path = folder.join(file.replace("\\ ", " "));
        if fs::metadata(&path).unwrap().modified().unwrap() >= begin && file != "fixture.rs" {
            // Edited while it was compiled: the next test compiles again.
            return library;
        }
        listed += &format!("{} {}\n", digest(&path).unwrap(), path.display());
    }
    assert!(listed.lines().count() > 1, "rustc lists the runtime files");
    fs::write(&list, listed).unwrap();
    library
}

fn unchanged(list: &str) -> bool {
    list.lines().all(|line| {
        let (known, path) = line.split_once(' ').unwrap();
        digest(Path::new(path)).is_some_and(|now| now == known)
    })
}

fn digest(path: &Path) -> Option<String> {
    Some(blake3::hash(&fs::read(path).ok()?).to_hex().to_string())
}
