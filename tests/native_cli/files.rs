//! Packaged file reads, streams and contracts against the interpreter.
use super::*;
use serde_json::{Value, json};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStringExt,
};

const SCOPE: &str = include_str!("../fixtures/native-coverage/file-scope.tes");
const STREAM: &str = include_str!("../fixtures/native-coverage/file-stream.tes");
const BYTES: &str = include_str!("../fixtures/native-coverage/file-bytes.tes");
const CONTRACT: &str = include_str!("../fixtures/native-coverage/contract-file.tes");

/// Three nested scopes whose innermost callback fails by `mode`: a checked
/// division, a returned error, or no failure before the closes.
const NESTED: &str = "use std.fs as fs
use std.io (print, printOrFail)

main(mode) : Int → Result Int IOError ←
  _ ← printOrFail(\"before\")
  size ← fs.withFile(\"data\", ReadOnly, first ↦ outer(first, mode))?
  _ ← printOrFail(\"after\")
  Ok(size)

outer(first, mode) ←
  size ← fs.withFile(\"sub/data\", ReadOnly, second ↦ inner(second, mode))?
  rest ← fs.readUpTo(2, first)?
  Ok(size + length(rest))

inner(second, mode) ←
  size ← fs.withFile(\"third\", ReadOnly, third ↦ body(third, mode))?
  rest ← fs.readUpTo(2, second)?
  Ok(size + length(rest))

body(third, mode) ←
  bytes ← fs.readUpTo(3, third)?
  _ ← print(\"inside\")?
  extra ← if mode = 1 then fs.withFile(\"absent\", ReadOnly, file ↦ fs.readUpTo(1, file))? else bytes
  Ok(length(bytes) + quotient(length(extra), mode))
";

/// Byte values used across later reads, scopes, branches and the result.
const LIFETIMES: &str = "use std.fs (streamFile, tryReadBytes, withFile, readUpTo)

main(n) : Int → Result (Seq Bytes) IOError ←
  kept ← takeUpTo(2, streamFile(3, \"data\"))?
  early ← tryReadBytes(\"data\", 100)?
  pair ← (tryReadBytes(\"sub/data\", 100)?, n)
  chosen ← if n > 1 then early else tryReadBytes(\"third\", 100)?
  scoped ← withFile(\"third\", ReadOnly, file ↦ mixed(file, pair.0))?
  again ← match tryReadBytes(\"data\", n)
    Ok(bytes) → length(bytes)
    Err(_) → length(early)
  rest ← streamFile(2, \"data\")
  _ ← tryReadBytes(\"third\", 100)?
  tail ← takeUpTo(9, rest)?
  total ← length(chosen) + scoped + again + length(tail) + length(pair.0)
  if total = quotient(total, n) then Ok(kept) else Ok(tail)

mixed(file, outer) ←
  first ← readUpTo(1, file)?
  second ← readUpTo(9, file)?
  Ok(length(first) + 10 × length(second) + 100 × length(outer))
";

/// Nested state that grows across reads, is kept from before the scope, and is
/// owned when a read, an open or a later division fails.
const COLLECTED: &str = "use std.collections as c
use std.fs as fs
use std.io (printOrFail)
use std.seq as seq

type Log ← ⟨sizes: Seq (Int, String) ∥ seen: Map Int (Seq Int) ∥ kept: Seq (Seq String)⟩

main(path, n) : String × Int → Result (Log, Log, Int) IOError ←
  begun ← note(start(n), 0)
  _ ← printOrFail(\"begun\")
  log ← fs.withFile(path, ReadOnly, file ↦ pump(file, n, begun))?
  _ ← printOrFail(log.sizes[0].1)
  total ← fold((all, entry) ↦ all + entry.0, 0, log.sizes)
  Ok((log, begun, quotient(100, total - 8)))

nothing() : () → Seq (Int, String) ← []
groups() : () → Seq (Int, Seq Int) ← []
start(n) : Int → Log ← ⟨sizes: nothing() ∥ seen: c.mapFromEntries(groups()) ∥ kept: [[f\"{n}\"], []]⟩

alone(n) : Int → Seq Int ← [n]
one(size) : Int → Seq (Int, String) ← [(size, f\"read {size}\")]

note(log, size) : Log × Int → Log ←
  old ← if c.containsKey(size, log.seen) then c.mapGet(size, log.seen) else alone(size)
  ⟨sizes: seq.append(log.sizes, one(size)) ∥ seen: c.mapInsert(size, seq.append(old, alone(length(log.sizes))), log.seen) ∥ kept: log.kept⟩

pump(file, n, begun) ←
  match loopFuel(state ↦ advance(file, n, state), 6, first(begun))
    Ok(state) → state
    Err(state) → state

first(log) : Log → Result Log IOError ← Ok(log)

advance(file, n, state) ←
  match state
    Err(error) → Stop(Err(error))
    Ok(log) →
      match fs.readUpTo(n, file)
        Err(error) → Stop(Err(error))
        Ok(chunk) → if length(chunk) = 0 then Stop(Ok(log)) else Continue(Ok(note(log, length(chunk))))
";

struct Fixture<'a> {
    backend: &'a str,
    tools: &'a Path,
    files: PathBuf,
}

impl Fixture<'_> {
    fn grants(&self, reads: &[&str]) -> Vec<OsString> {
        let mut root = OsString::from("--fs-root=");
        root.push(&self.files);
        [OsString::from("--stdout"), "--json".into(), root]
            .into_iter()
            .chain(reads.iter().map(|name| format!("--read={name}").into()))
            .collect()
    }

    /// Exact status, committed output and diagnostic bytes.
    fn compare(&self, source: &Path, binary: &Path, flags: &[OsString], input: &str) -> Output {
        let actual = call(Command::new(binary).args(flags), self.tools, input);
        let expected = call(
            Command::new(TESSERA).arg("run").arg(source).args(flags),
            self.tools,
            input,
        );
        assert_eq!(
            (actual.status, &actual.stdout, &actual.stderr),
            (expected.status, &expected.stdout, &expected.stderr),
            "{}: {flags:?} {input}: {}\n{}",
            self.backend,
            String::from_utf8_lossy(&actual.stderr),
            String::from_utf8_lossy(&expected.stderr),
        );
        actual
    }
}

/// Run with every close of a granted file failing after it took effect.
fn failing_closes(fixture: &Fixture<'_>, command: &[&OsStr], input: &str) -> (Output, usize) {
    let trace = fixture.files.with_extension("trace");
    let mut strace = Command::new("/usr/bin/strace");
    strace.args(["-f", "-qq", "-o"]).arg(&trace);
    for name in ["data", "sub/data", "third"] {
        strace.arg("-P").arg(fixture.files.join(name));
    }
    strace.args(["-e", "trace=close", "-e", "inject=close:error=EIO"]);
    let output = call(strace.args(command), fixture.tools, input);
    let log = fs::read_to_string(&trace).expect("the close test requires strace");
    (output, log.matches("(INJECTED)").count())
}

/// How often each opened file is closed: before Linux 7.2, which refuses the
/// flag of the first `openat2`, a file has a handle as well.
fn closes_of_a_file(fixture: &Fixture<'_>, command: &[&OsStr], input: &str) -> usize {
    let trace = fixture.files.with_extension("trace");
    let mut strace = Command::new("/usr/bin/strace");
    strace.args(["-f", "-qq", "-e", "trace=openat2", "-o"]);
    call(strace.arg(&trace).args(command), fixture.tools, input);
    let log = fs::read_to_string(&trace).expect("the close test requires strace");
    1 + usize::from(log.contains(" = -1 EINVAL"))
}

fn failure(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap()
}

pub(super) fn verify(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
) {
    let requirement = root.join("requirement.json");
    let root = root.join(format!("{backend}-files"));
    let files = root.join("root");
    fs::create_dir_all(files.join("sub")).unwrap();
    fs::write(files.join("data"), b"abcdefgh").unwrap();
    fs::write(files.join("sub/data"), b"abc").unwrap();
    fs::write(files.join("third"), b"abcde").unwrap();
    fs::write(files.join("linked"), b"abc").unwrap();
    fs::hard_link(files.join("linked"), files.join("other")).unwrap();
    fs::write(root.join("secret"), b"secret").unwrap();
    symlink("../secret", files.join("escape")).unwrap();
    symlink("data", files.join("alias")).unwrap();
    symlink("sub", files.join("directory")).unwrap();
    let fixture = Fixture {
        backend,
        tools,
        files,
    };
    let compiled = |name: &str, text: &str, effects: &[&str]| {
        let source = root.join(format!("{name}.tes"));
        let binary = root.join(name);
        fs::write(&source, text).unwrap();
        let result = build(&source, &binary)
            .args(["--native-effects", "--dependency-inventory"])
            .output()
            .unwrap();
        success(&result);
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["launcher"], "native-provider-v1");
        assert_eq!(report["host_effects"], json!(effects));
        (source, binary)
    };

    let (source, binary) = compiled("scope", SCOPE, &["io.stdout", "fs.readFile"]);
    let run = |flags: &[OsString], input: &str| fixture.compare(&source, &binary, flags, input);
    success(&run(&fixture.grants(&["data"]), r#"["data",2]"#));
    success(&run(
        &fixture.grants(&["data", "sub/data"]),
        r#"["sub/data",2]"#,
    ));
    let failed = failure(&run(&fixture.grants(&["data"]), r#"["data",8]"#));
    assert_eq!(failed["operation"], "quotient");
    for (key, error) in [
        ("escape", "Denied"),
        ("alias", "Denied"),
        ("directory/data", "Denied"),
        ("../secret", "Denied"),
        ("sub/../data", "Denied"),
        ("./data", "Denied"),
        ("sub//data", "Denied"),
        ("/etc/passwd", "Denied"),
        ("linked", "Denied"),
        ("sub", "Denied"),
        ("absent", "NotFound"),
    ] {
        let input = json!([key, 2]).to_string();
        let output = run(&fixture.grants(&["data", key]), &input);
        assert_eq!(output.stdout, b"before\n");
        let failed = failure(&output);
        assert_eq!(failed["operation"], "withFile.acquire", "{key}");
        assert_eq!(
            failed["message"],
            format!("withFile.acquire: {error}"),
            "{key}"
        );
        // An ungranted key is denied before the path is examined.
        let failed = failure(&run(&fixture.grants(&["data"]), &input));
        assert_eq!(failed["message"], "withFile.acquire: Denied", "{key}");
    }
    let failed = failure(&run(&fixture.grants(&[]), r#"["data",2]"#));
    assert_eq!(failed["message"], "withFile.acquire: Denied");

    // Launch errors precede input. A non-Unicode key can match no program path.
    let stdout = OsString::from("--stdout");
    let json_flag = OsString::from("--json");
    let native = OsString::from_vec(b"--read=\xff".to_vec());
    let mut with_native = fixture.grants(&["data"]);
    with_native.push(native.clone());
    success(&run(&with_native, r#"["data",2]"#));
    with_native.push(native);
    let mut twice = fixture.grants(&["data"]);
    twice.push(twice[2].clone());
    let mut missing = OsString::from("--fs-root=");
    missing.push(root.join("absent"));
    for flags in [
        with_native,
        twice,
        fixture.grants(&["data", "data"]),
        fixture.grants(&[""]),
        vec![stdout.clone(), json_flag.clone(), missing],
        vec![stdout.clone(), json_flag.clone(), "--fs-root=".into()],
        vec![stdout.clone(), json_flag.clone(), "--read=data".into()],
    ] {
        let output = run(&flags, "malformed");
        assert_eq!(failure(&output)["class"], "diagnostic");
        assert!(output.stdout.is_empty());
    }
    let output = run(&[stdout, json_flag], "malformed");
    assert_eq!(failure(&output)["operation"], "fs.readFile");

    // The operator cannot grant more than the package manifest allows.
    let package = root.join("package");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(package.join("src/main.tes"), SCOPE).unwrap();
    fs::write(
        package.join("tessera.toml"),
        "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = true\nreads = ['data']\n",
    )
    .unwrap();
    let limited = root.join("limited");
    success(
        &build(&package, &limited)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let flags = fixture.grants(&["data", "sub/data"]);
    success(&fixture.compare(&package, &limited, &flags, r#"["data",2]"#));
    let output = fixture.compare(&package, &limited, &flags, r#"["sub/data",2]"#);
    assert_eq!(failure(&output)["message"], "withFile.acquire: Denied");

    let (source, binary) = compiled("stream", STREAM, &["io.stdout", "fs.readFile"]);
    for (size, bound, status) in [
        (3, 2, 0),
        (3, 9, 0),
        (8, 1, 0),
        (3, 0, 0),
        (0, 1, 1),
        (3, -1, 1),
    ] {
        let input = json!(["data", size, bound]).to_string();
        let output = fixture.compare(&source, &binary, &fixture.grants(&["data"]), &input);
        assert_eq!(output.status.code(), Some(status), "{output:?}");
    }
    let output = fixture.compare(
        &source,
        &binary,
        &fixture.grants(&["escape"]),
        r#"["escape",3,1]"#,
    );
    assert_eq!(failure(&output)["message"], "streamFile.acquire: Denied");

    let (source, binary) = compiled("bytes", BYTES, &["io.stdout", "fs.read"]);
    for (limit, status) in [(8, 0), (7, 1), (-1, 1)] {
        let input = json!(["data", limit]).to_string();
        let output = fixture.compare(&source, &binary, &fixture.grants(&["data"]), &input);
        assert_eq!(output.status.code(), Some(status), "{output:?}");
    }

    let (source, binary) = compiled("contract", CONTRACT, &["io.stdout", "fs.readFile"]);
    for (input, class, committed) in [
        ("2", None, "before\nchecked\n⟨result: Ok([97, 98])⟩\n"),
        ("-1", Some("precondition"), "before\n"),
        ("5", Some("postcondition"), "before\nchecked\n"),
    ] {
        let output = fixture.compare(&source, &binary, &fixture.grants(&["data"]), input);
        assert_eq!(output.stdout, committed.as_bytes());
        match class {
            Some(class) => assert_eq!(failure(&output)["class"], class),
            None => success(&output),
        }
    }

    for (name, operation, text) in [
        (
            "write",
            "tryWriteText",
            "use std.fs (tryWriteText)\nmain(path) : String → Result Unit IOError ← tryWriteText(path, \"x\")\n",
        ),
        (
            "map",
            "mapStream",
            "use std.fs (streamFile)\nmain(path) : String → Result (Seq Int) IOError ←\n  takeUpTo(1, mapStream(chunk ↦ Ok(length(chunk)), streamFile(4, path)))\n",
        ),
        // A repeated stream would outlive the launcher's release rule.
        (
            "loop",
            "streamFile",
            "use std.fs (streamFile)\nmain(n) : Int → Result Int IOError ← tryFold(step, 0, [1, n])\nstep(total, k) : Int × Int → Result Int IOError ←\n  chunks ← takeUpTo(k, streamFile(3, \"data\"))?\n  Ok(total + length(chunks))\n",
        ),
    ] {
        let source = root.join(format!("refused-{name}.tes"));
        fs::write(&source, text).unwrap();
        let binary = root.join(format!("refused-{name}"));
        let dump = binary.with_extension("ssa");
        let output = build(&source, &binary)
            .args(["--native-effects", "--json", "--dump-ssa"])
            .arg(&dump)
            .output()
            .unwrap();
        let failed = failure(&output);
        assert_eq!(failed["class"], "unsupported_target", "{name}: {failed}");
        assert_eq!(failed["operation"], operation, "{name}: {failed}");
        assert!(!binary.exists() && !dump.exists());
    }

    let (source, binary) = compiled(
        "repeat",
        "use std.fs (readBytes, withFile, readUpTo)\nuse std.io (printOrFail)\nmain(path, n) : String × Int → Result Int IOError ←\n  size ← withFile(path, ReadOnly, file ↦ show(path, file))?\n  Ok(iterate(step, n, size))\nshow(path, file) ←\n  _ ← printOrFail(path)\n  part ← readUpTo(1, file)?\n  Ok(length(part))\nstep(total) ← total + length(readBytes(\"data\", 9))\n",
        &["io.stdout", "fs.read", "fs.readFile"],
    );
    for input in [r#"["data",3]"#, r#"["third",0]"#, r#"["absent",1]"#] {
        let grants = fixture.grants(&["data", "third", "absent"]);
        fixture.compare(&source, &binary, &grants, input);
    }

    // Every scope still closes once, and each failing close is reported.
    let reads = ["data", "sub/data", "third", "absent"];
    let (source, binary) = compiled("nested", NESTED, &["io.stdout", "fs.readFile"]);
    for (mode, operation, cleanup) in [
        ("0", "quotient", 3),
        ("1", "withFile.acquire", 3),
        ("2", "withFile.release", 2),
    ] {
        for json_flag in [true, false] {
            let mut flags = fixture.grants(&reads);
            flags.retain(|flag| json_flag || flag != "--json");
            let flags: Vec<_> = flags.iter().map(OsString::as_os_str).collect();
            let native = [&[binary.as_os_str()][..], &flags].concat();
            let interpreted = [
                &[TESSERA.as_ref(), "run".as_ref(), source.as_os_str()][..],
                &flags,
            ]
            .concat();
            let (actual, closed) = failing_closes(&fixture, &native, mode);
            let (expected, expected_closed) = failing_closes(&fixture, &interpreted, mode);
            let closes = 3 * closes_of_a_file(&fixture, &native, mode);
            assert_eq!(
                (closed, expected_closed),
                (closes, closes),
                "{backend}: {mode}"
            );
            assert_eq!(
                (actual.status, &actual.stdout, &actual.stderr),
                (expected.status, &expected.stdout, &expected.stderr),
                "{backend}: {mode}"
            );
            assert_eq!(actual.stdout, b"before\ninside\n");
            if json_flag {
                let failed = failure(&actual);
                assert_eq!(failed["operation"], operation);
                assert_eq!(failed["cleanup"].as_array().unwrap().len(), cleanup);
            }
        }
    }

    let (source, binary) = compiled("lifetimes", LIFETIMES, &["fs.read", "fs.readFile"]);
    let grants = fixture.grants(&reads);
    for input in ["2", "1", "8", "-1", "0"] {
        fixture.compare(&source, &binary, &grants, input);
    }
    success(&fixture.compare(&source, &binary, &grants, "1"));

    let (source, binary) = compiled("collected", COLLECTED, &["io.stdout", "fs.readFile"]);
    for input in [
        r#"["data",1]"#,
        r#"["data",3]"#,
        r#"["data",-1]"#,
        r#"["absent",3]"#,
        "[1]",
    ] {
        fixture.compare(&source, &binary, &grants, input);
    }
    success(&fixture.compare(&source, &binary, &grants, r#"["data",1]"#));

    // 64 reads of 2 MiB fit in a 64 MiB address space: a value is freed once
    // no later step can use it.
    fs::write(fixture.files.join("large"), vec![0; 2 << 20]).unwrap();
    let mut text = String::from(
        "use std.fs (tryReadBytes)\nmain(n) : Int → Result Int IOError ← r6(n)\nr0(n) ←\n  bytes ← tryReadBytes(\"large\", 9000000)?\n  Ok(length(bytes) + n)\n",
    );
    for depth in 1..=6 {
        text += &format!(
            "r{depth}(n) ←\n  a ← r{0}(n)?\n  b ← r{0}(n)?\n  Ok(a + b)\n",
            depth - 1
        );
    }
    let (_, binary) = compiled("bounded", &text, &["fs.read"]);
    let output = call(
        Command::new("/bin/sh")
            .args(["-c", "ulimit -v 65536 && exec \"$0\" \"$@\""])
            .arg(&binary)
            .args(fixture.grants(&["large"])),
        tools,
        "0",
    );
    success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("⟨result: Ok({})⟩\n", 64 * (2 << 20))
    );

    // The checker rejects an effectful predicate, directly or through a helper.
    for (name, effect, clause) in [
        (
            "requires",
            "io.stdout",
            "requires isOk(print(\"predicate\"))",
        ),
        ("ensures", "io.stdout", "ensures isOk(print(\"predicate\"))"),
        ("helper", "fs.read", "requires n > 0 ∧ readable(\"data\")"),
    ] {
        let source = root.join(format!("predicate-{name}.tes"));
        fs::write(
            &source,
            format!(
                "use std.fs (tryReadBytes)\nuse std.io (print, printOrFail)\nreadable(key) ← isOk(tryReadBytes(key, 10))\nmain(n) : Int → Result Int IOError\n  spec\n    {clause}\n  ←\n    _ ← printOrFail(\"body\")\n    Ok(n)\n"
            ),
        )
        .unwrap();
        let binary = root.join(format!("predicate-{name}"));
        let dump = binary.with_extension("ssa");
        let output = build(&source, &binary)
            .args(["--native-effects", "--json", "--dump-ssa"])
            .arg(&dump)
            .output()
            .unwrap();
        assert!(output.stdout.is_empty(), "{output:?}");
        let failed = failure(&output);
        let message = failed["message"].as_str().unwrap();
        assert!(
            message.contains("contract predicate must be pure")
                && message.contains(&format!("possible effect '{effect}'")),
            "{message}"
        );
        assert!(!binary.exists() && !dump.exists());
    }

    // A package without general values at the entry is refused before a dump
    // or an executable is written, whatever effects it advertises.
    let original = fs::read(&requirement).unwrap();
    let mut older: Value = serde_json::from_slice(&original).unwrap();
    let features = older["identity"]["features"].as_array_mut().unwrap();
    features.retain(|feature| feature != "ordered-values-v16");
    features.extend([json!("ordered-stdio"), json!("ordered-files-v1")]);
    features.sort_by_key(Value::to_string);
    let old = root.join("old-runtime");
    fs::create_dir(&old).unwrap();
    for entry in fs::read_dir(requirement.with_file_name("runtime")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), old.join(entry.file_name())).unwrap();
    }
    let manifest = old.join("runtime-manifest.json");
    let mut identity: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    identity["identity"] = older["identity"].clone();
    fs::write(&manifest, identity.to_string()).unwrap();
    let old_requirement = root.join("old-requirement.json");
    fs::write(&old_requirement, older.to_string()).unwrap();
    let build_old = |source: &Path, binary: &Path, flags: &[&str]| {
        Command::new(TESSERA)
            .arg("build")
            .arg(source)
            .arg("-o")
            .arg(binary)
            .args(["--backend", backend, "--json"])
            .args(flags)
            .arg("--runtime-dir")
            .arg(&old)
            .arg("--runtime-requirement")
            .arg(&old_requirement)
            .arg("--dump-ssa")
            .arg(binary.with_extension("ssa"))
            .env("PATH", tools)
            .output()
            .unwrap()
    };
    fs::write(
        root.join("stdio.tes"),
        include_str!("../fixtures/native-coverage/contract-effects.tes"),
    )
    .unwrap();
    for name in ["stdio", "scope", "stream", "bytes", "contract"] {
        let binary = root.join(format!("old-{name}"));
        let source = root.join(format!("{name}.tes"));
        let failed = failure(&build_old(&source, &binary, &["--native-effects"]));
        assert_eq!(failed["class"], "unsupported_target");
        assert!(
            failed["message"]
                .as_str()
                .unwrap()
                .contains("does not advertise ordered effects with general values"),
            "{failed}"
        );
        assert!(!binary.exists() && !binary.with_extension("ssa").exists());
    }
    // The same package still serves entries without effects.
    let source = root.join("pure.tes");
    fs::write(&source, "main(n) : Int → Int ← n + 1\n").unwrap();
    let binary = root.join("old-pure");
    success(&build_old(&source, &binary, &[]));
    success(&call(&mut Command::new(&binary), tools, "1"));
}
