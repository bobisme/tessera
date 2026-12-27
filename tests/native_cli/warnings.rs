//! Warnings of the compiler in packaged programs, against `run`. Stock builds
//! print other places (bn-382g0), so they are not compared.
use super::{TESSERA, bytes, call, flat, fs, success};
use std::{path::Path, process::Command};

/// The build flag, the program and its inputs. The last input of each fails.
type Program = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);

const PROGRAMS: &[Program] = &[
    // The scalar form: two warnings, of a helper and of the entry.
    (
        "numbers",
        "",
        "helper(n: I64) → I64 ←
  y ← Err(\"b\")
  n + 1
main(n: I64) → I64 ←
  x ← None
  z ← Err(1)
  helper(n)
",
        &["2", "9223372036854775807"],
    ),
    (
        "text",
        "",
        "main(s: String) → String ←
  x ← Err(\"a\")
  s
",
        &["[\"é\"]", "[1]"],
    ),
    (
        "values",
        "",
        "main(n: Int, xs: Seq String) → Result (F64, Int) String ←
  a ← toF64(n) + 0.5
  x ← Err(\"a\")
  if length(xs) = 0 then Err(\"none\") else Ok((a, length(xs)))
",
        &["[9007199254740993,[\"é\"]]", "[1,[\"é\"]]", "[1,[]]"],
    ),
    (
        "effects",
        "native-effects",
        "use std.io (printOrFail as print)
main(n: Int) → Int ←
  x ← Err(\"a\")
  _ ← print(\"out\")
  xs ← [4, 5, 6]
  xs[n]
",
        &["2", "3"],
    ),
    (
        "tasks",
        "native-effects",
        "use std.io (printOrFail as print)
use std.task as task
child(n: I64) → I64 ←
  y ← Err(\"b\")
  _ ← print(\"child\")
  n + 1
main(n: I64) → (I64, I64) ←
  x ← Err(\"a\")
  task.both(unit ↦ child(n), unit ↦ child(n + 1), [\"io.stdout\"])
",
        &["2", "9223372036854775807"],
    ),
    // It handles signals too.
    ("held", "native-effects", HELD, &["9007199254740993", "0"]),
];

const HELD: &str = "use std.io (printOrFail as print)
use std.task as task
main(n: Int) → (F64, Int) ←
  x ← Err(\"a\")
  a ← toF64(n) + 0.5
  (a, task.bracket(n, k ↦ quotient(12, k), (k, outcome) ↦ print(\"released\")))
";

const LOOP: &str = "use std.task as task
main(n: Int) → Int ←
  _ ← task.requestStop()
  _ ← task.serve(unit ↦ n, k ↦ (), reason ↦ ())
  n
";

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let script = "exec \"$@\" 2>&1";
    for &(name, flag, body, inputs) in PROGRAMS {
        let source = root.join(format!("{backend}-warned-{name}.tes"));
        let native = root.join(format!("{backend}-warned-{name}"));
        fs::write(&source, body).unwrap();
        let mut command = build(backend, &source, &native, tools);
        if !flag.is_empty() {
            command.arg(format!("--{flag}"));
        }
        success(&command.output().unwrap());
        for (at, input) in inputs.iter().enumerate() {
            for json in [false, true] {
                let mut flags = Vec::new();
                flags.extend((!flag.is_empty()).then_some("--stdout"));
                flags.extend(json.then_some("--json"));
                // Each stream alone, and then both in one, for their order.
                for merged in [false, true] {
                    let command = |program: &Path| {
                        if !merged {
                            return Command::new(program);
                        }
                        let mut shell = Command::new("/bin/sh");
                        shell.args(["-c", script, "sh"]).arg(program);
                        shell
                    };
                    let mut run = command(Path::new(TESSERA));
                    run.arg("run").arg(&source).args(&flags);
                    let expected = call(&mut run, tools, input);
                    let actual = call(command(&native).args(&flags), tools, input);
                    let context = format!("{backend} {name} {input} {flags:?}");
                    assert_eq!(actual.status.code(), expected.status.code(), "{context}");
                    let texts = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
                    assert_eq!(
                        [&actual.stdout, &actual.stderr].map(|bytes| texts(bytes)),
                        [&expected.stdout, &expected.stderr].map(|bytes| texts(bytes)),
                        "{context}"
                    );
                    let works = at + 1 < inputs.len();
                    assert_eq!(actual.status.success(), works, "{context}");
                    let shown = texts(&actual.stdout) + &texts(&actual.stderr);
                    assert_eq!(shown.contains(": warning: unused"), works, "{context}");
                }
            }
        }
    }
    // An older launcher would not know this metadata.
    let missing = "does not advertise programs with warnings";
    let quiet = "main(n: Int) → Int ← n\n";
    let loud = "main(n: Int) → Int ←\n  x ← Err(1)\n  n\n";
    let programs = [("quiet", quiet, "", ""), ("loud", loud, "", missing)];
    bytes::older_package(root, backend, tools, "launcher-warnings-v1", &programs);
    let streams = "does not advertise file streams in brackets, serve loops or beside tasks";
    let read = "use std.fs (streamFile)\nuse std.task as task\nn(r) : Result (Seq Bytes) IOError → Int ← match r\n  Ok(all) → length(all)\n  Err(_) → 0\n";
    let plain = format!("{read}main(p) : String → Int ← n(takeUpTo(1, streamFile(1, p)))\n");
    let bracket = format!(
        "{read}main(p) : String → Int ← task.bracket(p, p ↦ n(takeUpTo(1, streamFile(1, p))), (p, o) ↦ ())\n"
    );
    let tasks = format!(
        "{read}main(p) : String → (Int, Int) ← task.both(u ↦ n(takeUpTo(1, streamFile(1, p))), u ↦ 1, [])\n"
    );
    let serve = format!(
        "{read}main(p) : String → Unit ← task.serve(u ↦ n(takeUpTo(1, streamFile(1, p))), n ↦ task.requestStop(), r ↦ ())\n"
    );
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("plain", &plain, "native-effects", ""),
        ("bracket", &bracket, "native-effects", streams),
        ("tasks", &tasks, "native-effects", streams),
        ("serve", &serve, "native-effects", streams),
    ];
    bytes::older_package(root, backend, tools, "task-streams-v1", &programs);
    let files = "does not advertise withFile in a program with brackets, serve loops or tasks";
    let read = "use std.fs (withFile, readUpTo)\nuse std.task as task\nn(p) : String → Int ← match withFile(p, ReadOnly, f ↦ readUpTo(1, f))\n  Ok(all) → length(all)\n  Err(_) → 0\n";
    let plain = format!("{read}main(p) : String → Int ← n(p)\n");
    let bracket = format!("{read}main(p) : String → Int ← task.bracket(p, n, (p, o) ↦ ())\n");
    let tasks = format!("{read}main(p) : String → (Int, Int) ← task.both(u ↦ n(p), u ↦ 1, [])\n");
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("plain", &plain, "native-effects", ""),
        ("bracket", &bracket, "native-effects", files),
        ("tasks", &tasks, "native-effects", files),
    ];
    bytes::older_package(root, backend, tools, "task-files-v1", &programs);
    let input = "does not advertise standard input";
    let text = "use std.io (readText)\nmain(n) : Int → Result String IOError ← readText(n)\n";
    let octets = "use std.io (readBytes)\nmain(n) : Int → Result Bytes IOError ← readBytes(n)\n";
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("text", text, "native-effects", input),
        ("bytes", octets, "native-effects", input),
    ];
    bytes::older_package(root, backend, tools, "host-stdin-v1", &programs);
    let environment = "does not advertise the environment";
    let get = "use std.env (get)\nmain(name) : String → Bool ← isOk(get(name))\n";
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("get", get, "native-effects", environment),
    ];
    bytes::older_package(root, backend, tools, "host-env-v1", &programs);
    let writes = "does not advertise std.fs.writeText and tryWriteText";
    let plain = "use std.fs (writeText)\nmain(name) : String → Unit ← writeText(name, \"x\")\n";
    let modeled =
        "use std.fs (tryWriteText)\nmain(name) : String → Bool ← isOk(tryWriteText(name, \"x\"))\n";
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("writes", plain, "native-effects", writes),
        ("tries", modeled, "native-effects", writes),
    ];
    bytes::older_package(root, backend, tools, "host-writes-v1", &programs);
    let renames = "does not advertise std.fs.rename and tryRename";
    let plain = plain.replace("writeText", "rename");
    let modeled = modeled.replace("tryWriteText", "tryRename");
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("renames", &plain, "native-effects", renames),
        ("tries", &modeled, "native-effects", renames),
    ];
    bytes::older_package(root, backend, tools, "host-rename-v1", &programs);
    let seeds = "does not advertise std.random.systemSeed";
    let seed = "use std.random (systemSeed)\nmain(n) : Int → Bool ← isOk(systemSeed())\n";
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("seed", seed, "native-effects", seeds),
    ];
    bytes::older_package(root, backend, tools, "system-seed-v1", &programs);
    let paths = "does not advertise std.path.join and display";
    let join = "use std.path (fromText, join)\nmain(a) : String → Bool ← isOk(join(fromText(a), fromText(a)))\n";
    let display =
        "use std.path (fromText, display)\nmain(a) : String → String ← display(fromText(a))\n";
    let programs = [
        ("holds", HELD, "native-effects", ""),
        ("join", join, "native-effects", paths),
        ("display", display, "native-effects", paths),
    ];
    bytes::older_package(root, backend, tools, "path-text-v1", &programs);
    for (feature, program, missing) in [
        (
            "launcher-signals-v1",
            HELD,
            "does not advertise programs that handle signals",
        ),
        ("task-brackets-v1", HELD, "does not advertise task.bracket"),
        (
            "serve-loops-v1",
            LOOP,
            "does not advertise task.serve and task.requestStop",
        ),
    ] {
        let programs = [
            ("quiet", quiet, "", ""),
            ("held", program, "native-effects", missing),
        ];
        bytes::older_package(root, backend, tools, feature, &programs);
    }
}
