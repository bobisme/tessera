//! Timestamps on either side of a packaged entry, and in every layout between
//! them, compared with the interpreter. Stock builds refuse a Timestamp in a
//! program without effects. Then the wall clock, compared at faked times.
use super::{TESSERA, bytes, call, fake_clock::FakeClock, flat, fs, success};
use std::{
    path::Path,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

type Program = (&'static str, &'static str, &'static [&'static str]);

const PROGRAMS: &[Program] = &[
    // The whole range, and what is no signed 64-bit integer.
    (
        "alone",
        "main(t) : Timestamp → Timestamp ← t\n",
        &[
            "[0]",
            "[-1]",
            "[1766443200123456789]",
            "[-9223372036854775808]",
            "[9223372036854775807]",
            "[9223372036854775808]",
            "[-9223372036854775809]",
            "[3.5]",
            "[3.0]",
            "[true]",
            "[\"3\"]",
            "[null]",
            "[[3]]",
            "[{\"nanos\":3}]",
            "[]",
            "[1,2]",
            "3",
            "-5",
        ],
    ),
    (
        "shapes",
        "type Mark ← At(Timestamp) | Between(Timestamp, Timestamp) | Unset

main(a, b, o, r) : Timestamp × Timestamp × Option Timestamp × Result Timestamp Timestamp → ⟨a: Timestamp ∥ pair: (Timestamp, Int) ∥ o: Option Timestamp ∥ r: Result Timestamp Timestamp ∥ marks: Seq Mark ∥ same: Bool ∥ differ: Bool ∥ text: String⟩ ←
  ⟨a: a ∥ pair: (b, 1) ∥ o: o ∥ r: r ∥ marks: marks(a, b, o) ∥
   same: a = b ∥ differ: o ≠ Some(a) ∥ text: f\"{a} to {b}\"⟩

marks(a, b, o) : Timestamp × Timestamp × Option Timestamp → Seq Mark ←
  match o
    Some(t) → [At(t), Between(a, b), Unset]
    None → [Unset]
",
        &[
            "[3,-3,null,{\"ok\":-7}]",
            "[-1,-1,{\"some\":-1},{\"err\":9223372036854775807}]",
            "[0,0,{\"some\":0},{\"ok\":0}]",
            "[0,0,{\"some\":\"x\"},{\"ok\":0}]",
            "[0,0,null,{\"err\":1.5}]",
            "[0,null,null,{\"ok\":0}]",
        ],
    ),
    (
        "collections",
        "use std.seq as seq

main(xs, names, pick) : Seq Timestamp × Seq String × Timestamp → ⟨xs: Seq Timestamp ∥ rows: Seq (String, Timestamp) ∥ more: Seq Timestamp ∥ kept: Seq Timestamp ∥ found: Int ∥ last: Option Timestamp ∥ equal: Bool ∥ text: Seq String⟩ ←
  ⟨xs: xs ∥ rows: map(n ↦ (n, pick), names) ∥ more: seq.append(xs, [pick]) ∥
   kept: filter(x ↦ x ≠ pick, xs) ∥
   found: fold((n, x) ↦ if x = pick then n + 1 else n, 0, xs) ∥
   last: fold((_, x) ↦ Some(x), None, xs) ∥
   equal: xs = [pick] ∥ text: map(x ↦ f\"{x}\", xs)⟩
",
        &[
            "[[1,-2,3,1],[\"a\",\"é\"],1]",
            "[[],[],0]",
            "[[-9223372036854775808],[\"\"],-9223372036854775808]",
            "[[1,\"2\"],[],0]",
            "[[1,null],[],0]",
            "[[1,2.5],[],0]",
            "[7,[],0]",
        ],
    ),
];

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let named: Vec<_> = PROGRAMS
        .iter()
        .map(|&(name, source, inputs)| (format!("time-{name}"), source, inputs))
        .collect();
    let cases: Vec<_> = named
        .iter()
        .map(|(name, source, inputs)| ((name.as_str(), *source, *inputs), false))
        .collect();
    flat::compare(root, backend, tools, build, &cases);

    let missing = "does not advertise Timestamp arguments and results";
    let taken = "main(t) : Timestamp → Bool ← t = t\n";
    let given = "main(ts) : Seq Timestamp → Seq Timestamp ← ts\n";
    let unused = "main(n) : Int → Int ← n\n";
    let programs = [
        ("taken", taken, "", missing),
        ("given", given, "", missing),
        ("unused", unused, "", ""),
    ];
    bytes::older_package(root, backend, tools, "timestamp-values", &programs);
}

const CLOCK: &str = "use std.io (printOrFail)
use std.seq (append)
use std.time (fromUnixNanoseconds, unixNanoseconds, wallNow)
";

/// Programs that read the clock, with the letters that `FAKE_LOG` receives for
/// the first input at an ordinary time, before the result is written.
const READS: &[(&str, &str, &[&str], &str)] = &[
    (
        "once",
        "main() : () → Timestamp ← wallNow()\n",
        &["[]"],
        "r",
    ),
    // Two readings are neither merged nor moved across the output.
    (
        "around-output",
        "main() : () → Int ←
  a ← wallNow()
  _ ← printOrFail(\"between\")
  b ← wallNow()
  unixNanoseconds(b) - unixNanoseconds(a)
",
        &["[]"],
        "rwr",
    ),
    // Nor is one whose value is unused, or used twice.
    (
        "in-order",
        "main(n) : Int → ⟨first: Timestamp ∥ text: String ∥ gap: Int ∥ same: Bool⟩ ←
  _ ← printOrFail(\"start\")
  a ← wallNow()
  _ ← wallNow()
  _ ← printOrFail(f\"{a} {n}\")
  gap ← unixNanoseconds(wallNow()) - unixNanoseconds(wallNow())
  _ ← printOrFail(\"end\")
  ⟨first: a ∥ text: f\"{a}\" ∥ gap: gap ∥ same: a = wallNow()⟩
",
        &["7"],
        "wrrwrrwr",
    ),
    (
        "branch",
        "main(n) : Int → Int ←
  _ ← printOrFail(\"start\")
  if n > 5 then unixNanoseconds(wallNow()) else n
",
        &["1", "9"],
        "w",
    ),
    (
        "loop",
        "main(xs) : Seq Int → Seq Timestamp ←
  fold((seen, x) ↦ step(seen, x), [], xs)

step(seen, x) : Seq Timestamp × Int → Seq Timestamp ←
  _ ← printOrFail(f\"item {x}\")
  if x = 0 then seen else append(seen, [wallNow()])
",
        &["[[1,0,2]]", "[[]]"],
        "wrwwr",
    ),
    // A conversion and arithmetic can fail after the reading.
    (
        "converted",
        "main(n) : Int → Result Timestamp String ←
  now ← unixNanoseconds(wallNow())
  _ ← printOrFail(\"read\")
  if n = 0 then Err(\"none\") else Ok(fromUnixNanoseconds(now + n))
",
        &["1", "0", "9223372036854775807", "-9223372036854775808"],
        "rw",
    ),
];

/// The ends of the range, one step past each, and both sides of 1970, with the
/// first reading. A later one in the same run crosses the upper end. Both sides
/// of a comparison share the code that reads the clock, so these are fixed.
const TIMES: [(&str, &str); 9] = [
    ("1766443200 123456789", "1766443200123456789"),
    ("0 0", "0"),
    ("-1 999999999", "-1"),
    ("-1 0", "-1000000000"),
    ("-9223372037 145224192", "-9223372036854775808"),
    ("-9223372037 145224191", ""),
    ("9223372036 854775806", "9223372036854775806"),
    ("9223372036 854775807", "9223372036854775807"),
    ("9223372036 854775808", ""),
];
const ORDINARY: &str = TIMES[0].0;

/// Run at a faked time, and return what was read and written in order.
fn at(
    clock: &FakeClock,
    tools: &Path,
    time: &str,
    mut command: Command,
    input: &str,
) -> (Output, String) {
    clock.set(&mut command, time);
    let output = call(&mut command, tools, input);
    // The last writes are the result, in as many pieces as the writer likes.
    (output, clock.log().trim_end_matches('w').to_owned())
}

fn runs(source: &Path, binary: &Path, flags: &[&str]) -> [Command; 2] {
    let mut run = Command::new(TESSERA);
    run.arg("run").arg(source).arg("-");
    let mut commands = [run, Command::new(binary)];
    for command in &mut commands {
        command.args(flags);
    }
    commands
}

/// Reading the wall clock, compared with `tessera run` at faked times.
pub fn verify_clock(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &dyn Fn(&Path, &Path) -> Command,
) {
    let clock = FakeClock::new(root);
    let at = |time: &str, command, input: &str| at(&clock, tools, time, command, input);
    let compile = |name: &str, body: &str| {
        let source = root.join(format!("clock-{name}.tes"));
        let binary = root.join(format!("{backend}-clock-{name}"));
        fs::write(&source, format!("{CLOCK}\n{body}")).unwrap();
        let mut command = build(&source, &binary);
        success(&command.arg("--native-effects").output().unwrap());
        (source, binary)
    };
    let full = ["--clock-wall", "--stdout"];
    for &(name, body, inputs, letters) in READS {
        let (source, binary) = compile(name, body);
        for (time, _) in TIMES {
            for input in inputs {
                for json in [true, false] {
                    let flags = [&full[..], if json { &["--json"] } else { &[] }].concat();
                    let [run, native] = runs(&source, &binary, &flags);
                    let expected = at(time, run, input);
                    let actual = at(time, native, input);
                    assert_eq!(actual, expected, "{backend} {name} {input} at {time}");
                }
            }
        }
        let [run, native] = runs(&source, &binary, &full);
        for command in [run, native] {
            let (output, log) = at(ORDINARY, command, inputs[0]);
            success(&output);
            assert_eq!(log, letters.trim_end_matches('w'), "{backend} {name}");
        }

        // Every grant, also before a malformed input is read.
        for flags in [
            &[][..],
            &["--clock-wall"],
            &["--stdout"],
            &["--clock-wall", "--clock-wall"],
            &["--clock-wall", "--stdout", "--clock-wall"],
        ] {
            for input in [inputs[0], "[1", "x"] {
                for json in [true, false] {
                    let flags = [flags, if json { &["--json"] } else { &[] }].concat();
                    let [run, native] = runs(&source, &binary, &flags);
                    let expected = at(ORDINARY, run, input);
                    let actual = at(ORDINARY, native, input);
                    assert_eq!(actual, expected, "{backend} {name} {input} {flags:?}");
                }
            }
        }
    }

    let (source, binary) = (
        root.join("clock-once.tes"),
        root.join(format!("{backend}-clock-once")),
    );
    for (time, nanos) in TIMES {
        for command in runs(&source, &binary, &["--clock-wall"]) {
            let (output, log) = at(time, command, "[]");
            assert_eq!(log, "r");
            if nanos.is_empty() {
                assert_eq!(output.status.code(), Some(1), "{output:?}");
                let message = String::from_utf8(output.stderr).unwrap();
                assert_eq!(message, "signed time nanoseconds overflow\n");
            } else {
                let shown = format!("⟨result: Timestamp({nanos}ns)⟩\n");
                assert_eq!(String::from_utf8(output.stdout).unwrap(), shown);
            }
        }
    }

    // The real clock: between two readings of this process.
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let [_, mut native] = runs(&source, &binary, &["--clock-wall"]);
    let before = now().as_nanos();
    let output = call(&mut native, tools, "[]");
    let after = now().as_nanos();
    success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    let nanos = text
        .trim()
        .strip_prefix("⟨result: Timestamp(")
        .and_then(|text| text.strip_suffix("ns)⟩"));
    let nanos: u128 = nanos.expect(&text).parse().unwrap();
    assert!(
        (before..=after).contains(&nanos),
        "{before} {nanos} {after}"
    );

    // The flag of another clock binds this one, but does not grant it.
    for flag in ["--clock-monotonic", "--timer"] {
        let [run, native] =
            runs(&source, &binary, &[flag]).map(|mut run| call(&mut run, tools, "[]"));
        assert_eq!(String::from_utf8_lossy(&run.stderr), "wallNow: Denied\n");
        assert_eq!(native, run);
    }

    // An open file closes after the clock fails, and the package limits the
    // operator's grant.
    let files = root.join(format!("{backend}-clock-files"));
    fs::create_dir(&files).unwrap();
    fs::write(files.join("data"), "abc").unwrap();
    let grant = format!("--fs-root={}", files.display());
    let scoped = "use std.fs as fs
main() : () → Result Int IOError ←
  fs.withFile(\"data\", ReadOnly, file ↦ body(file))

body(file) ←
  first ← fs.readUpTo(2, file)?
  a ← wallNow()
  b ← wallNow()
  rest ← fs.readUpTo(2, file)?
  Ok(length(first) + length(rest) + unixNanoseconds(b) - unixNanoseconds(a))
";
    let (source, binary) = compile("scoped", scoped);
    for (time, _) in TIMES {
        let flags = [&grant[..], "--read=data", "--clock-wall", "--json"];
        let [run, native] = runs(&source, &binary, &flags);
        let expected = at(time, run, "[]");
        let actual = at(time, native, "[]");
        assert_eq!(actual, expected, "{backend} scoped at {time}");
    }

    let package = root.join(format!("{backend}-clock-package"));
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("src/main.tes"),
        format!("{CLOCK}\n{}", READS[1].1),
    )
    .unwrap();
    for (name, granted) in [("closed", ""), ("open", "wall_clock = true\n")] {
        let manifest = "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = true\n";
        fs::write(package.join("tessera.toml"), manifest.to_owned() + granted).unwrap();
        let binary = root.join(format!("{backend}-clock-{name}"));
        let mut command = build(&package, &binary);
        success(&command.arg("--native-effects").output().unwrap());
        for flags in [
            &["--json"][..],
            &["--stdout", "--json"],
            &["--clock-wall", "--stdout", "--json"],
        ] {
            let [run, native] = runs(&package, &binary, flags);
            let expected = at(ORDINARY, run, "[]");
            let actual = at(ORDINARY, native, "[]");
            assert_eq!(actual, expected, "{backend} package {name} {flags:?}");
            let passed = name == "open" && flags.len() == 3;
            assert_eq!(actual.0.status.success(), passed, "{actual:?}");
        }
    }
}

/// Clock programs that packaged builds refuse, and what they report.
pub fn verify_clock_refusals(root: &Path, backend: &str, build: &dyn Fn(&Path, &Path) -> Command) {
    const TASKS: &str =
        "a packaged program that opens a task scope or group cannot read a clock or sleep";
    const OTHER: &str = "standalone native effects support stdout, stderr, arguments, clocks and sleeping, explicit file reads and atomic replacement";
    let refused = root.join(format!("{backend}-clock-refused"));
    let source = root.join("clock-refused.tes");
    let refuse = |body: &str, flags: &[&str], operation: &str, message: &str| {
        fs::write(&source, body).unwrap();
        let output = build(&source, &refused)
            .args(flags)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert_eq!(failure["operation"], operation, "{failure}");
        let found = failure["message"].as_str().unwrap();
        assert!(found.contains(message), "{failure}");
        assert!(failure["declaration"]["line"].is_u64(), "{failure}");
        assert!(!refused.exists());
    };
    let effects = &["--native-effects"][..];
    refuse(
        "use std.task as task
use std.time (wallNow, unixNanoseconds)
now(unit) : Unit → Int ← unixNanoseconds(wallNow())
run(unit) : Unit → Option Int ← task.join(task.spawn(now, [\"time.wall\"]))
main() : () → Option Int ← task.scope(run)
",
        effects,
        "wallNow",
        TASKS,
    );
    // Also where only the entry reads the clock.
    refuse(
        "use std.task as task
use std.time (wallNow, unixNanoseconds)
one(unit) : Unit → Int ← 1
run(unit) : Unit → Option Int ← task.join(task.spawn(one, []))
main() : () → (Option Int, Int) ←
  t ← unixNanoseconds(wallNow())
  (task.scope(run), t)
",
        effects,
        "wallNow",
        TASKS,
    );
    // A sleep must let the other tasks run (bn-2lze). Until it does, a child, the
    // owner of a scope, a group and the entry around them are all refused.
    let tasks = |child: &str, owner: &str, entry: &str| {
        format!(
            "use std.task as task
use std.time (after, monotonicNow, nanoseconds, reached, sleep, sleepUntil)
child(unit) : Unit → Int ←
  _ ← {child}
  1
run(unit) : Unit → Option Int ←
  ticket ← task.spawn(child, [\"time.timer\", \"time.monotonic\"])
  _ ← {owner}
  task.join(ticket)
main() : () → Option Int ←
  _ ← {entry}
  task.scope(run)
"
        )
    };
    for (call, operation) in [
        ("sleep(nanoseconds(1))", "sleep"),
        ("reached(monotonicNow(), monotonicNow())", "monotonicNow"),
    ] {
        for place in 0..3 {
            let mut at = ["task.yield()"; 3];
            at[place] = call;
            refuse(&tasks(at[0], at[1], at[2]), effects, operation, TASKS);
        }
    }
    refuse(
        "use std.task as task
use std.time (sleepUntil)
wait(at, unit) : Instant × Unit → Unit ← sleepUntil(at)
main() : () → Int ←
  _ ← task.both(unit ↦ 1, unit ↦ 2, [])
  3
other(at) : Instant → Seq Unit ← task.mapConcurrent(2, x ↦ wait(at, ()), [1], [\"time.timer\"])
",
        &["--native-effects", "--only", "other"],
        "sleepUntil",
        TASKS,
    );
    refuse(
        "use std.time (formatTimestamp, wallNow)
main() : () → String ← formatTimestamp(wallNow(), \"UTC\", \"fixed-offset-v1\")
",
        effects,
        "formatTimestamp",
        OTHER,
    );
    refuse(
        "use std.time (wallNow)\nmain() : () → Timestamp ← wallNow()\n",
        &[],
        "wallNow",
        "ordered host effects are not supported by native SSA",
    );
}

/// Timestamps made from an Int in tasks, whose layouts they share.
pub fn verify_tasks(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &dyn Fn(&Path, &Path) -> Command,
) {
    let source = root.join("clock-tasks.tes");
    let binary = root.join(format!("{backend}-clock-tasks"));
    let body = "use std.task as task
use std.time (fromUnixNanoseconds, unixNanoseconds)
main(n) : Int → (Option Timestamp, Option Timestamp) ← task.scope(unit ↦ run(unit, n))

run(unit, n) ←
  at ← fromUnixNanoseconds(n)
  a ← task.spawn(unit ↦ at, [])
  b ← task.spawn(unit ↦ fromUnixNanoseconds(unixNanoseconds(at) + 1), [])
  (task.join(a), task.join(b))
";
    fs::write(&source, body).unwrap();
    let mut command = build(&source, &binary);
    success(&command.arg("--native-effects").output().unwrap());
    for input in ["[-1]", "[9223372036854775806]", "[9223372036854775807]"] {
        let [run, native] =
            runs(&source, &binary, &["--json"]).map(|mut run| call(&mut run, tools, input));
        assert_eq!(native, run, "{backend} tasks {input}");
    }
}
