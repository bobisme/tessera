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
    // Its precision warnings come after the others.
    (
        "values",
        "",
        "main(n: Int, xs: Seq String) → Result (F64, Int) String ←
  a ← n + 0.5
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
    // It handles signals too. Its precision warning comes last.
    ("held", "native-effects", HELD, &["9007199254740993", "0"]),
];

const HELD: &str = "use std.io (printOrFail as print)
use std.task as task
main(n: Int) → (F64, Int) ←
  x ← Err(\"a\")
  a ← n + 0.5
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
