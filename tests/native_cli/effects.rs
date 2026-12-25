//! Effects over general values: every value kind crosses printing, scoped
//! reads, arguments, failures and loops, and is compared with the interpreter.
//! Packaged runs use a checking allocator, so a double or early release fails.
use super::{TESSERA, call, fs, success};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

/// A value kind: its type, a value made from `n`, and an unrelated one.
const KINDS: &[(&str, &str, &str, &str)] = &[
    ("int", "Int", "n × 3", "n + 1"),
    ("text", "String", "f\"t{n}é\"", "\"\""),
    ("ints", "Seq Int", "[n, 2, n]", "[]"),
    ("texts", "Seq String", "[\"a\", f\"b{n}\"]", "[]"),
    (
        "option",
        "Option String",
        "if n > 1 then Some(f\"s{n}\") else None()",
        "None()",
    ),
    (
        "variant",
        "Shape",
        "if n > 2 then Named(f\"n{n}\", [1, n]) else if n = 1 then Round(n) else Empty()",
        "Empty()",
    ),
    (
        "record",
        "⟨a: String ∥ b: Seq Int ∥ c: Option Shape⟩",
        "⟨a: f\"r{n}\" ∥ b: [n] ∥ c: Some(Named(\"k\", [n]))⟩",
        "⟨a: \"\" ∥ b: [] ∥ c: None()⟩",
    ),
    (
        "result",
        "Result (Option Shape) String",
        "if n > 3 then Err(f\"bad{n}\") else Ok(Some(Round(n)))",
        "Err(\"none\")",
    ),
    (
        "map",
        "Map String Int",
        "frequencies([\"a\", f\"k{n}\", \"a\"])",
        "frequencies([\"z\"])",
    ),
];

const HEADER: &str = "use std.cli as cli
use std.error (context)
use std.fs as fs
use std.io (print, printOrFail, printError)

type Shape ← Round(Int) | Named(String, Seq Int) | Empty

";

/// `first` is live across every effect. The input selects a failed open, a
/// denied read, a checked failure inside or outside the scope, or success.
const EVERY: &str = "main(n) : Int → Result ({type}) IOError ←
  first ← make(n)
  part ← quotient(12, n)
  _ ← printOrFail(f\"one {part}\\n\")
  value ← fs.withFile(if n = 1 then \"absent\" else \"data\", ReadOnly, file ↦ inner(file, n))?
  _ ← printError(\"done\\n\")?
  tail ← quotient(12, n - 6)
  _ ← print(f\"end {tail}\\n\")?
  Ok(if n = 2 then spare(n) else if n > 7 then first else value)

inner(file, n) ←
  part ← fs.readUpTo(n - 1, file)?
  size ← length(part)
  _ ← print(f\"read {size}\\n\")?
  more ← if n = 3 then fs.tryReadBytes(\"escape\", 5)? else part
  Ok(make(length(more) + quotient(8, n - 5)))

make(n) : Int → {type} ← {make}

spare(n) : Int → {type} ← {spare}
";

/// A main that reports its own errors, as a command-line tool does.
const MAIN: &str = "main(n) : Int → Result ({type}) String ←
  first ← make(n)
  _ ← mapErr(ignored ↦ \"print failed\", print(\"one\\n\"))?
  other ← if n = 3 then Err(f\"stop {n}\")? else spare(n)
  _ ← mapErr(ignored ↦ \"report failed\", printError(\"two\\n\"))?
  if n = 1 then Err(\"last\") else if n = 2 then Ok(other) else Ok(first)

make(n) : Int → {type} ← {make}

spare(n) : Int → {type} ← {spare}
";

type Program<'a> = (&'a str, &'a str, &'a [&'a str]);

const VALUES: &[Program<'_>] = &[
    (
        "bytes",
        "main(n) : Int → Result (Bytes, Option Bytes, Bool) IOError ←
  a ← fs.tryReadBytes(\"data\", 100)?
  b ← fs.tryReadBytes(if n = 1 then \"empty\" else \"sub/data\", 100)?
  c ← if n > 2 then a else b
  Ok((c, if n > 3 then Some(b) else None(), a = c))
",
        &["1", "2", "3", "4"],
    ),
    // A quotient of large numbers, and a failure after an effect.
    (
        "quotients",
        "main(n) : Int → Result F64 IOError ←
  half ← n ÷ 3
  _ ← print(f\"half {half}\\n\")?
  part ← quotient(12, n - 9007199254740995)
  Ok(half + toF64(n) + toF64(part))
",
        &["1", "9007199254740993", "9007199254740995"],
    ),
    // Errors are equal whatever site returned them.
    (
        "errors",
        "main(n) : Int → (Bool, Bool, Result Bytes IOError) ←
  a ← fs.tryReadBytes(\"absent\", 9)
  b ← fs.tryReadBytes(if n = 1 then \"absent\" else \"escape\", 9)
  c ← fs.tryReadBytes(\"data\", n)
  (a = b, a = c, if n > 14 then c else b)
",
        &["0", "1", "15"],
    ),
    (
        "error-main",
        "main(n) : Int → Result Unit IOError ←
  _ ← print(\"a\")?
  _ ← match n
    _ if n = 1 → fs.tryReadBytes(\"absent\", 5)?
    _ if n = 2 → fs.withFile(\"absent\", ReadOnly, f ↦ fs.readUpTo(3, f))?
    _ → fs.withFile(\"data\", ReadOnly, f ↦ fs.tryReadBytes(\"other\", 3))?
  print(\"b\")
",
        &["1", "2", "3"],
    ),
    (
        "loop-prints",
        "main(n) : Int → Result Int String ← tryFold(step, 10, [1, 2, n, 5])

step(total, x) : Int × Int → Result Int String ←
  part ← quotient(total, x)
  _ ← mapErr(ignored ↦ \"print\", print(f\"{x} {part}\\n\"))?
  if x = 7 then Err(f\"seven after {total}\") else Ok(total + x)
",
        &["0", "1", "7"],
    ),
    (
        "loop-reads",
        "main(n) : Int → Result (Seq String) IOError ← tryFold(step, start(), [0, 3, n, 2])

start() : () → Seq String ← [\"s\"]

step(kept, k) : Seq String × Int → Result (Seq String) IOError ←
  part ← fs.withFile(if k = 5 then \"absent\" else \"data\", ReadOnly, f ↦ fs.readUpTo(k, f))?
  whole ← fs.tryReadBytes(\"sub/data\", 9)?
  size ← length(part) + length(whole)
  _ ← print(f\"{size} \")?
  last ← kept[length(kept) - 1]
  more ← size + quotient(6, k + 1)
  Ok([last, f\"{more}\"])
",
        &["-1", "1", "5"],
    ),
    (
        "loop-chunks",
        "main(limit) : Int → Result (Result Int Int) IOError ←
  fs.withFile(\"data\", ReadOnly, file ↦ Ok(loopFuel(total ↦ advance(file, total), limit, 0)))

advance(file, total) ←
  match fs.readUpTo(4, file)
    Err(_) → Stop(0 - 1)
    Ok(chunk) → if length(chunk) = 0 then Stop(total) else Continue(total + length(chunk))
",
        &["0", "2", "4", "5", "9"],
    ),
    // Views of text made in this invocation cross printing and failures.
    (
        "text-bytes",
        "main(n) : Int → Result (String, Bytes) String ←
  made ← f\"é{n}日\"
  raw ← encodeUtf8(made)
  part ← slice(n, length(raw), raw)
  size ← length(part)
  _ ← mapErr(ignored ↦ \"print\", print(f\"{size}\\n\"))?
  text ← mapErr(ignored ↦ badAt(part), decodeUtf8(part))?
  _ ← mapErr(ignored ↦ \"print\", print(text))?
  Ok((slice(0, 1, text), part))

badAt(part) : Bytes → String ←
  at ← utf8ErrorOffset(decodeUtf8(part))
  f\"bad at {at}\"
",
        &["0", "1", "2", "3", "6", "7", "-1"],
    ),
    (
        "inputs",
        "main(s, xs, o) : String × Seq String × Option Int → Result ⟨s: String ∥ xs: Seq String⟩ String ←
  _ ← printOrFail(s)
  k ← match o
    Some(v) → v
    None → 0
  part ← quotient(10, k)
  if part = 1 then Err(s) else Ok(⟨s: s ∥ xs: xs⟩)
",
        &[
            r#"["x",["a","é"],{"some":3}]"#,
            r#"["",[],null]"#,
            r#"["x",["a"],{"some":9}]"#,
            r#"["x",[1],null]"#,
            r#"["x"]"#,
            "[",
        ],
    ),
    (
        "returned",
        "type ReadError ← Read(IOError) | At(String, IOError) | Both(IOError, IOError)
type SizeError ← Size(Int, String) | Nothing
type Error ← ErrorSet (ReadError, SizeError)

main(n: Int) → Result Int Error ←
  _ ← mapErr(Read, print(\"start\\n\"))?
  first ← mapErr(Read, fs.withFile(\"data\", ReadOnly, f ↦ fs.readUpTo(n, f)))?
  sized ← checked(first)?
  next ← mapErr(e ↦ At(\"next\", e), fs.tryReadBytes(\"sub/data\", n - 10))?
  last ← both(fs.tryReadBytes(\"absent\", 1))?
  Ok(sized + length(next) + last)

checked(bytes: Bytes) → Result Int Error ←
  if length(bytes) == 3 then Err(Size(3, \"three\")) else if length(bytes) == 4 then Err(Nothing()) else Ok(length(bytes))

both(read: Result Bytes IOError) → Result Int Error ←
  match read
    Ok(_) → Ok(0)
    Err(e) → Err(Both(e, e))
",
        &["-1", "3", "4", "5", "12", "13"],
    ),
    (
        "error-text",
        "main(n: Int) → Result (String, Int) String ←
  shown ← match fs.tryReadBytes(\"absent\", n)
    Ok(_) → \"read\"
    Err(e) → f\"[{e}] {e}\"
  _ ← mapErr(e ↦ f\"print: {e}\", print(shown))?
  part ← context(f\"part {n}\", fs.withFile(\"data\", ReadOnly, f ↦ fs.readUpTo(n, f)))?
  whole ← context(\"whole\", fs.tryReadBytes(\"sub/data\", n))?
  Ok((shown, length(part) + length(whole)))
",
        &["-1", "2", "3", "20"],
    ),
    // The message of a failure in a clause needs an index or a range.
    (
        "clause-lanes",
        "total(xs: Seq I64, i: Int) → I64
  spec
    ensures result + xs[i] - xs[i] = sum(xs)
    ensures length(slice(0, i, xs)) = i
  ← fold((a, b) ↦ a + b, 0, xs)

main(n: Int) → Result I64 IOError ←
  _ ← print(\"start\")?
  Ok(total(if n = 5 then [9223372036854775807, -1, 1, 1] else [1, 2, 3], n))
",
        &["1", "2", "3", "-1", "5"],
    ),
];

const DECODE: &str = "
decodeAll(words) : Seq NativeString → Result String IOError ← tryFold(add, \"\", words)

add(out, word) : String × NativeString → Result String IOError ←
  text ← cli.decode(word)?
  Ok(f\"{out}{text}|\")
";

const ARGUMENTS: &[Program<'_>] = &[
    (
        "count",
        "main() : () → Result Int IOError ←
  words ← cli.args()?
  _ ← print(\"counted\\n\")?
  Ok(length(words))
",
        &[""],
    ),
    (
        "decode",
        "main() : () → Result (String, Bool) IOError ←
  words ← cli.args()?
  again ← cli.args()?
  text ← decodeAll(again)?
  Ok((text, words = again))
",
        &[""],
    ),
    (
        "tool",
        "main() : () → Result Unit String ←
  words ← mapErr(ignored ↦ \"no arguments\", cli.args())?
  texts ← mapErr(ignored ↦ \"not text\", decodeAll(words))?
  _ ← if length(words) = 0 then Err(\"usage\")? else ()
  path ← mapErr(ignored ↦ \"not text\", cli.decode(words[0]))?
  body ← mapErr(ignored ↦ f\"{path}: cannot read\", fs.withFile(path, ReadOnly, f ↦ fs.readUpTo(100, f)))?
  size ← length(body)
  mapErr(ignored ↦ \"cannot write\", print(f\"{texts} {size}\\n\"))
",
        &[""],
    ),
    // A native string keeps its identity inside other values, whether or not
    // it is text.
    (
        "values",
        "type Box ← Full(NativeString, Int) | Void

main(n) : Int → Result (Bool, Bool, String) IOError ←
  words ← cli.args()?
  box ← if length(words) > 1 then Full(words[n], 2) else Void()
  text ← match box
    Full(word, _) → cli.decode(word)?
    Void → \"void\"
  Ok((words[n] = words[0], ⟨w: words[n]⟩ = ⟨w: words[0]⟩, text))
",
        &["0", "1", "-1"],
    ),
];

struct Grid<'a> {
    root: PathBuf,
    files: PathBuf,
    tools: &'a Path,
    backend: &'a str,
}

struct Compiled<'a> {
    grid: &'a Grid<'a>,
    source: PathBuf,
    binary: PathBuf,
}

impl Compiled<'_> {
    /// The command, and the trace of the files it opened under the root.
    fn run(&self, native: bool, trace: bool, flags: &[OsString], input: &str) -> (Output, String) {
        let log = self.source.with_extension("trace");
        let mut line: Vec<OsString> = if native {
            vec![self.binary.clone().into()]
        } else {
            vec![TESSERA.into(), "run".into(), self.source.clone().into()]
        };
        line.extend(flags.iter().cloned());
        let mut heap = Vec::new();
        if native && Path::new("/usr/lib/libc_malloc_debug.so").exists() {
            heap = vec![
                "LD_PRELOAD=/usr/lib/libc_malloc_debug.so",
                "GLIBC_TUNABLES=glibc.malloc.check=3:glibc.malloc.perturb=165",
            ];
        }
        if trace {
            let mut strace: Vec<OsString> = ["/usr/bin/strace", "-f", "-qq", "-e"]
                .map(OsString::from)
                .to_vec();
            strace.extend(["trace=open,openat,openat2".into(), "-o".into()]);
            strace.push(log.clone().into());
            for pair in &heap {
                strace.extend(["-E".into(), pair.into()]);
            }
            line.splice(0..0, strace);
        }
        let mut command = Command::new(&line[0]);
        command.args(&line[1..]);
        if !trace {
            command.envs(heap.iter().map(|pair| pair.split_once('=').unwrap()));
        }
        let output = call(&mut command, self.grid.tools, input);
        let mut opened = String::new();
        if trace {
            for line in fs::read_to_string(&log).unwrap().lines() {
                let names = [
                    "data", "sub", "absent", "escape", "empty", "other", "secret",
                ];
                if names.iter().any(|name| {
                    line.contains(&format!("\"{name}\"")) || line.contains(&format!("/{name}\""))
                }) {
                    // Drop the process number.
                    opened += line.split_once(' ').unwrap().1.trim_start();
                    opened.push('\n');
                }
            }
        }
        (output, opened)
    }

    fn compare(&self, trace: bool, flags: &[OsString], input: &str) -> Output {
        let (actual, opened) = self.run(true, trace, flags, input);
        let (expected, reference) = self.run(false, trace, flags, input);
        assert_eq!(
            (actual.status, &actual.stdout, &actual.stderr),
            (expected.status, &expected.stdout, &expected.stderr),
            "{} {} {flags:?} {input}: {}\n{}",
            self.grid.backend,
            self.source.display(),
            String::from_utf8_lossy(&actual.stderr),
            String::from_utf8_lossy(&expected.stderr),
        );
        assert_eq!(opened, reference, "{} {input}", self.source.display());
        actual
    }

    /// Standard output that accepts nothing.
    fn compare_full(&self, flags: &[OsString], input: &str) {
        let run = |command: &mut Command| {
            use std::io::Write;
            let mut child = command
                .args(flags)
                .stdin(Stdio::piped())
                .stdout(fs::File::create("/dev/full").unwrap())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // An entry without arguments does not read its input.
            let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
            let output = child.wait_with_output().unwrap();
            (output.status, String::from_utf8(output.stderr).unwrap())
        };
        assert_eq!(
            run(&mut Command::new(&self.binary)),
            run(Command::new(TESSERA).arg("run").arg(&self.source)),
            "{} {input}",
            self.source.display()
        );
    }
}

impl Grid<'_> {
    fn grants(&self, streams: &[&str], reads: &[&str]) -> Vec<OsString> {
        let mut root = OsString::from("--fs-root=");
        root.push(&self.files);
        let streams = streams.iter().map(OsString::from);
        let reads = reads.iter().map(|key| format!("--read={key}").into());
        streams.chain([root]).chain(reads).collect()
    }

    fn compile(
        &self,
        build: &impl Fn(&Path, &Path) -> Command,
        name: &str,
        body: &str,
    ) -> Compiled<'_> {
        let compiled = Compiled {
            grid: self,
            source: self.root.join(format!("{name}.tes")),
            binary: self.root.join(name),
        };
        fs::write(&compiled.source, format!("{HEADER}{body}")).unwrap();
        let output = build(&compiled.source, &compiled.binary)
            .arg("--native-effects")
            .output()
            .unwrap();
        success(&output);
        compiled
    }
}

const STREAMS: &[&str] = &["--json", "--stdout", "--stderr"];
const READS: &[&str] = &["data", "sub/data", "empty", "absent", "escape", "other"];

fn grid<'a>(root: &Path, backend: &'a str, tools: &'a Path, part: &str) -> Grid<'a> {
    let root = root.join(format!("{backend}-{part}"));
    let files = root.join("root");
    fs::create_dir_all(files.join("sub")).unwrap();
    fs::write(files.join("data"), b"alpha,1\nbeta,2\n").unwrap();
    fs::write(files.join("sub/data"), b"xyz").unwrap();
    fs::write(files.join("empty"), b"").unwrap();
    fs::write(root.join("secret"), b"no").unwrap();
    std::os::unix::fs::symlink("../secret", files.join("escape")).unwrap();
    Grid {
        root,
        files,
        tools,
        backend,
    }
}

/// Launches that each lack one grant: an unbound stream, then ungranted keys,
/// then no filesystem at all.
fn partial(grid: &Grid<'_>) -> [Vec<OsString>; 3] {
    [
        grid.grants(&["--json", "--stdout"], READS),
        grid.grants(STREAMS, &["absent"]),
        STREAMS.iter().map(OsString::from).collect(),
    ]
}

/// Every value kind through one of the two templates.
pub(super) fn kinds(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
    mains: bool,
) {
    let (part, template) = if mains {
        ("effect-mains", MAIN)
    } else {
        ("effect-kinds", EVERY)
    };
    let grid = grid(root, backend, tools, part);
    let full = grid.grants(STREAMS, READS);
    for &(kind, ty, make, spare) in KINDS {
        let body = template
            .replace("{type}", ty)
            .replace("{make}", make)
            .replace("{spare}", spare);
        let compiled = grid.compile(&build, kind, &body);
        let mut passed = 0;
        for input in ["0", "1", "2", "3", "4", "5", "6", "8"] {
            let output = compiled.compare(false, &full, input);
            passed += u32::from(output.status.success());
        }
        assert!((1..8).contains(&passed), "{kind}: {passed}");
        compiled.compare_full(&full, "4");
        for flags in &partial(&grid) {
            compiled.compare(false, flags, "4");
        }
    }
}

pub(super) fn values(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
) {
    let grid = grid(root, backend, tools, "effect-values");
    let full = grid.grants(STREAMS, READS);
    for &(name, body, inputs) in VALUES {
        let compiled = grid.compile(&build, name, body);
        for input in inputs {
            compiled.compare(true, &full, input);
        }
        compiled.compare_full(&full, inputs[1]);
        for flags in &partial(&grid) {
            compiled.compare(true, flags, inputs[1]);
        }
        if name == "bytes" {
            // The trace sees a granted read, and nothing before a grant.
            let opened = |flags: &[OsString]| compiled.run(true, true, flags, "2").1;
            assert!(opened(&full).contains("data"), "{}", opened(&full));
            assert_eq!(opened(&partial(&grid)[1]), "");
        }
    }

    // A value made in an iteration ends with it: 4000 reads of 64 KiB, with
    // their arguments and errors, fit in a 64 MiB address space.
    fs::write(grid.files.join("large"), vec![7; 1 << 16]).unwrap();
    let compiled = grid.compile(
        &build,
        "bounded",
        "main(n) : Int → Result Int IOError ←
  match loopFuel(step, n, 0)
    Ok(total) → Ok(total)
    Err(total) → Ok(total)

step(total) ←
  match one()
    Ok(size) → Continue(total + size)
    Err(_) → Stop(total)

one() : () → Result Int IOError ←
  words ← cli.args()?
  path ← cli.decode(words[0])?
  scoped ← fs.withFile(path, ReadOnly, f ↦ fs.readUpTo(65536, f))?
  whole ← fs.tryReadBytes(path, 65536)?
  missing ← match fs.tryReadBytes(\"absent\", 5)
    Ok(_) → 0
    Err(_) → 1
  Ok(length(scoped) + length(whole) + missing)
",
    );
    let output = call(
        Command::new("/bin/sh")
            .args(["-c", "ulimit -v 65536 && exec \"$0\" \"$@\""])
            .arg(&compiled.binary)
            .args(grid.grants(&["--args"], &["large", "absent"]))
            .args(["--", "large"]),
        tools,
        "2000",
    );
    success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("⟨result: Ok({})⟩\n", 2000 * ((2 << 16) + 1))
    );
}

pub(super) fn arguments(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
) {
    let grid = grid(root, backend, tools, "arguments");
    let many: Vec<_> = (0..700).map(|n| format!("w{n}").into_bytes()).collect();
    let many: Vec<_> = many.iter().map(Vec::as_slice).collect();
    let long = vec![b'q'; 100_000];
    let lists: &[&[&[u8]]] = &[
        &[],
        &[b"data"],
        &[b""],
        &[b"a b", b" ", b""],
        &["é".as_bytes(), "日本".as_bytes(), "🙂".as_bytes()],
        &[b"x\ny", b"\t"],
        &[b"\xff"],
        &[b"ok", b"a\xffb", b"z"],
        &[b"\xc3", b"\xc3"],
        // The text form of the word before it is still a different word.
        &[b"\xff", b"ff"],
        &[b"absent", b"data"],
        &[b"escape"],
        &[b"--", b"--json", b"-"],
        &many,
        &[&long],
    ];
    let with = |flags: &[OsString], words: Option<&[&[u8]]>| {
        let mut flags = flags.to_vec();
        if let Some(words) = words {
            flags.push("--".into());
            flags.extend(words.iter().map(|word| OsStr::from_bytes(word).to_owned()));
        }
        flags
    };
    let mut full = grid.grants(STREAMS, READS);
    full.push("--args".into());
    for &(name, body, inputs) in ARGUMENTS {
        let body = if body.contains("decodeAll") {
            format!("{body}{DECODE}")
        } else {
            body.into()
        };
        let compiled = grid.compile(&build, name, &body);
        let mut passed = 0;
        for input in inputs {
            for words in lists {
                let output = compiled.compare(false, &with(&full, Some(words)), input);
                passed += u32::from(output.status.success());
            }
            // Granted without the separator, there are no words.
            compiled.compare(true, &full, input);
            compiled.compare(true, &with(&full, Some(lists[1])), input);
        }
        assert!(passed > 0, "{name}");
        // Diagnostics of the launch precede input and effects.
        let all = grid.grants(STREAMS, READS);
        let twice = [&full[..], &["--args".into()]].concat();
        for flags in [&all[..], &twice, &["--args".into()], &[]] {
            for words in [None, Some(lists[0]), Some(lists[1])] {
                compiled.compare(true, &with(flags, words), inputs[0]);
            }
        }
    }

    // The package manifest limits the grant.
    let package = grid.root.join("package");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("src/main.tes"),
        format!("{HEADER}{}", ARGUMENTS[0].1),
    )
    .unwrap();
    for (name, args) in [("closed", ""), ("open", "args = true\n")] {
        fs::write(
            package.join("tessera.toml"),
            format!("[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = true\n{args}"),
        )
        .unwrap();
        let compiled = Compiled {
            grid: &grid,
            source: package.clone(),
            binary: grid.root.join(name),
        };
        success(
            &build(&package, &compiled.binary)
                .arg("--native-effects")
                .output()
                .unwrap(),
        );
        let flags = ["--json", "--stdout", "--args"].map(OsString::from);
        let output = compiled.compare(false, &with(&flags, Some(lists[1])), "");
        assert_eq!(output.status.success(), name == "open", "{output:?}");
    }

    // The launcher has no text for a native string, so none is published.
    for (name, ty, value) in [
        ("one", "NativeString", "words[0]"),
        ("all", "Seq NativeString", "words"),
        ("some", "Option NativeString", "Some(words[0])"),
    ] {
        let source = grid.root.join(format!("refused-{name}.tes"));
        let binary = grid.root.join(format!("refused-{name}"));
        fs::write(
            &source,
            format!("use std.cli as cli\nmain() : () → Result ({ty}) IOError ←\n  words ← cli.args()?\n  Ok({value})\n"),
        )
        .unwrap();
        let output = build(&source, &binary)
            .arg("--native-effects")
            .output()
            .unwrap();
        assert!(!output.status.success() && !binary.exists());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("as input or result of main"),
            "{output:?}"
        );
    }
}
