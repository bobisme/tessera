//! `std.csv` read from a file in chunks, compared with the interpreter for
//! every error and for chunks that end anywhere.
use super::{HEAP_CHECK, TESSERA, bytes, call, success};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

const SOURCE: &str = include_str!("../fixtures/native-csv.tes");
const ROOMY: [i64; 3] = [1000, 1000, 1000];

/// Input, limits (field, row, total), a required column and the outcome.
type Case = (Vec<u8>, [i64; 3], &'static str, &'static str);

fn cases() -> Vec<Case> {
    let mut cases: Vec<(&[u8], _, _, _)> = vec![
        (b"a,b\r\n1,\"x,\"\"y\"\"\r\nz\"\r\n", ROOMY, "b", "Ok("),
        (
            "\u{feff}näme,日本\n🙂é,\"日\n本\"\n".as_bytes(),
            ROOMY,
            "日本",
            "Ok(",
        ),
        (
            "a,b\n\"é🙂\"\"\",\"\"\nlast,row".as_bytes(),
            ROOMY,
            "",
            "Ok(",
        ),
        (b"a\n\n\n", ROOMY, "", "Ok("),
        (
            b"a,b\n\"a\"\",\"\"b\",\"c\"\n\"x\"\",\",\"y\"\n\"\"\"\",\"\"\"\"\"\"\"\"\n",
            ROOMY,
            "",
            "Ok(",
        ),
        (b"", ROOMY, "", "MissingHeader"),
        (b"a\n\"x\ny", ROOMY, "", "UnfinishedQuote"),
        (b"a\nx\xc3", ROOMY, "", "UnfinishedCharacter"),
        (b"a\n\xf0\x9f\x99", ROOMY, "", "UnfinishedCharacter"),
        (b"a\nx\xffy\n", ROOMY, "", "InvalidUtf8"),
        (b"a\n\xed\xa0\x80\n", ROOMY, "", "InvalidUtf8"),
        (b"a,b\n1,2\"\n", ROOMY, "", "QuoteInField"),
        (b"a,b\n\"1\"2,3\n", ROOMY, "", "TextAfterQuote"),
        (b"a,b,a\n", ROOMY, "", "DuplicateColumn"),
        (b"a,b\n1,2\n", ROOMY, "c", "MissingColumn"),
        (b"a,b\n1,2\n3\n", ROOMY, "", "FieldCount"),
        (
            "a,b\nééé,2\n".as_bytes(),
            [3, 1000, 1000],
            "",
            "FieldTooLong",
        ),
        (b"a,b\n1234567,2\n", [1000, 5, 1000], "", "RowTooLong"),
        (b"a\n\"12\n34\n56\"\n", [1000, 6, 1000], "", "RowTooLong"),
        (b"a\n1\n2\n3\n4\n", [1000, 1000, 6], "", "InputTooLong"),
        (b"a\n", [1000, -1, 1000], "", "InvalidLimits"),
        (b"a,b\nreject,1\n", ROOMY, "", "InvalidField"),
    ];
    let long = ["a\n\"", &"日本語\n".repeat(30), "\"\n"].concat();
    cases.push((long.as_bytes(), ROOMY, "", "Ok("));
    let cases = cases.into_iter();
    cases.map(|(a, b, c, d)| (a.to_vec(), b, c, d)).collect()
}

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &dyn Fn(&Path, &Path) -> Command) {
    let source = root.join("csv.tes");
    let binary = root.join(format!("{backend}-csv"));
    fs::write(&source, SOURCE).unwrap();
    success(
        &build(&source, &binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let files = root.join(format!("{backend}-csv-files"));
    fs::create_dir(&files).unwrap();
    let compare = |files: &Path, input: &Value, grant: &str| {
        let run = |command: &mut Command| {
            let root = format!("--fs-root={}", files.display());
            command.args(["--json", &root, grant]);
            call(command, tools, &input.to_string())
        };
        let mut native = Command::new(&binary);
        // A double or early release fails under a checking allocator.
        if Path::new(HEAP_CHECK).exists() {
            native.env("LD_PRELOAD", HEAP_CHECK);
            let tunables = "glibc.malloc.check=3:glibc.malloc.perturb=165";
            native.env("GLIBC_TUNABLES", tunables);
        }
        let actual = run(&mut native);
        let expected = run(Command::new(TESSERA).arg("run").arg(&source));
        assert_eq!(
            (actual.status.code(), &actual.stdout, &actual.stderr),
            (expected.status.code(), &expected.stdout, &expected.stderr),
            "{backend} {input}: {}",
            String::from_utf8_lossy(&actual.stderr),
        );
        String::from_utf8([actual.stdout, actual.stderr].concat()).unwrap()
    };
    let cases = cases();
    let codes: BTreeSet<_> = cases.iter().map(|case| case.3).collect();
    // `Ok(` and the 14 codes.
    assert_eq!(codes.len(), 15);
    let next = AtomicUsize::new(0);
    let check = |at: usize, case: &Case| {
        let (bytes, [field, row, total], required, outcome) = case;
        let files = files.join(at.to_string());
        fs::create_dir(&files).unwrap();
        fs::write(files.join("rows.csv"), bytes).unwrap();
        let required = [*required].into_iter().filter(|name| !name.is_empty());
        let required: Vec<_> = required.collect();
        let sizes: BTreeSet<_> = (1..=6)
            .chain([bytes.len().max(1), bytes.len() + 1])
            .collect();
        for size in sizes {
            let input = json!([{"size": size, "field": field, "row": row, "total": total,
                                "required": required}]);
            let found = compare(&files, &input, "--read=rows.csv");
            assert!(found.contains(outcome), "{input}: {found}");
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(at) else { break };
                    check(at, case);
                }
            });
        }
    });

    // An I/O error in the error set names where it came from.
    let input = json!([{"size": 3, "field": 9, "row": 9, "total": 9, "required": []}]);
    assert!(compare(&files, &input, "--read=other").contains("Read(Denied)"));
    let missing = compare(&files, &input, "--read=rows.csv");
    assert!(missing.contains("Read(NotFound)") && missing.contains("\"related\""));
}

/// What a returned error set reports, without the cost of a reader.
pub fn verify_errors(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &dyn Fn(&Path, &Path) -> Command,
) {
    let program = "use std.fs as fs
type ReadError ← Read(Int, IOError)
type BothErrors ← Both(IOError, IOError)
type Other ← Named(String)
type Error ← ErrorSet (BothErrors, Other, ReadError)

main(n) : Int → Result Int Error ←
  _ ← if n = 0 then Err(Named(\"zero\")) else Ok(n)
  size ← mapErr(e ↦ Read(n, e), fs.withFile(\"rows\", ReadOnly, file ↦ body(file, n)))?
  if n = 3 then both(n) else Ok(size)

body(file, n) ←
  first ← fs.readUpTo(2, file)?
  rest ← if n = 2 then fs.withFile(\"absent\", ReadOnly, other ↦ fs.readUpTo(1, other))? else first
  Ok(length(rest))

both(n) : Int → Result Int Error ←
  match (fs.tryReadBytes(\"absent\", n), fs.tryReadBytes(\"rows\", 0))
    (Err(a), Err(b)) → Err(Both(a, b))
    _ → Ok(n)
"
    .replace(
        "  _ ← if n = 0 then Err(Named(\"zero\")) else Ok(n)\n",
        "  _ ← checked(n)?\n",
    ) + "\nchecked(n) : Int → Result Int Other ← if n = 0 then Err(Named(\"zero\")) else Ok(n)\n";
    let source = root.join("error-set.tes");
    let binary = root.join(format!("{backend}-error-set"));
    fs::write(&source, &program).unwrap();
    success(
        &build(&source, &binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let files = root.join(format!("{backend}-error-files"));
    fs::create_dir(&files).unwrap();
    fs::write(files.join("rows"), "abc").unwrap();
    let mut related = 0;
    for close in [false, true] {
        for n in 0..5 {
            for flags in [&["--json"][..], &[]] {
                let run = |command: &[&std::ffi::OsStr]| {
                    let mut strace = Command::new("/usr/bin/strace");
                    let mut run = if close {
                        // Every close of the file fails after it took effect.
                        strace.args(["-f", "-qq", "-o", "/dev/null", "-P"]);
                        strace.arg(files.join("rows"));
                        strace.args(["-e", "trace=close", "-e", "inject=close:error=EIO"]);
                        strace.arg(command[0]);
                        strace
                    } else {
                        Command::new(command[0])
                    };
                    run.args(&command[1..]).args(flags);
                    run.arg(format!("--fs-root={}", files.display()));
                    run.args(["--read=rows", "--read=absent"]);
                    call(&mut run, tools, &n.to_string())
                };
                let actual = run(&[binary.as_ref()]);
                let expected = run(&[TESSERA.as_ref(), "run".as_ref(), source.as_ref()]);
                assert_eq!(
                    (actual.status.code(), &actual.stdout, &actual.stderr),
                    (expected.status.code(), &expected.stdout, &expected.stderr),
                    "{backend} {n} close={close} {flags:?}: {}\n{}",
                    String::from_utf8_lossy(&actual.stderr),
                    String::from_utf8_lossy(&expected.stderr),
                );
                let report = String::from_utf8_lossy(&actual.stderr);
                related += usize::from(report.contains("\"related\""));
            }
        }
    }
    assert!(related > 2, "{related}");
    let missing = "does not advertise error sets that contain IOError";
    let bare =
        "use std.fs as fs\nmain(n) : Int → Result Bytes IOError ← fs.tryReadBytes(\"a\", n)\n";
    let programs = [
        ("wrapped", program.as_str(), "native-effects", missing),
        ("bare", bare, "native-effects", ""),
    ];
    bytes::older_package(root, backend, tools, "io-error-sets", &programs);
}
