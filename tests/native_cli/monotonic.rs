//! The monotonic clock, durations and sleeping. `tessera run`, stock builds and
//! packaged builds run on one preloaded clock, which moves only as the test
//! says. The programs under test are the ones that ship.
use super::{TESSERA, bytes, call, fake_clock::FakeClock, flat, fs, success};
use std::{
    path::Path,
    process::{Command, Output},
    time::{Duration, Instant},
};

const CLOCK: &str = "use std.io (printOrFail)
use std.time (addDuration, after, asNanoseconds, milliseconds, monotonicNow, nanoseconds, reached, seconds, since, sleep, sleepUntil, subtractDuration, unixNanoseconds, wallNow)
";

struct Program {
    name: &'static str,
    body: &'static str,
    inputs: &'static [&'static str],
    /// What the clock sees for the first input when it moves only in a sleep:
    /// `m` a reading, `s` a sleep and its nanoseconds, `w` a line of output.
    log: &'static str,
}

const PROGRAMS: &[Program] = &[
    // Readings and sleeps are neither merged, moved nor dropped, and a deadline
    // that has passed is one reading.
    Program {
        name: "order",
        body: "main(a, b) : Int × Int → (Int, Int) ←
  start ← monotonicNow()
  _ ← printOrFail(\"first\")
  _ ← sleep(nanoseconds(a))
  _ ← printOrFail(\"second\")
  middle ← monotonicNow()
  _ ← sleepUntil(after(start, nanoseconds(b)))
  _ ← monotonicNow()
  _ ← printOrFail(\"third\")
  end ← monotonicNow()
  (asNanoseconds(since(middle, start)), asNanoseconds(since(end, start)))
",
        inputs: &[
            "[5,12]",
            "[12,5]",
            "[7,7]",
            "[0,0]",
            "[0,-1]",
            "[-1,5]",
            "[-9223372036854775808,0]",
            "[9223372036854775807,0]",
            "[1,9223372036854775807]",
            "[3000000000,3000000001]",
        ],
        log: "mws5wmms7mmwm",
    },
    // Every conversion and checked operation at the ends of its range.
    Program {
        name: "arithmetic",
        body: "main(op, a, b) : Int × Int × Int → (Int, Bool) ←
  _ ← printOrFail(\"start\")
  d ← compute(op, a, b)
  (asNanoseconds(d), d = nanoseconds(a))

compute(op, a, b) : Int × Int × Int → Duration ← match op
  0 → milliseconds(a)
  1 → seconds(a)
  2 → addDuration(nanoseconds(a), nanoseconds(b))
  3 → subtractDuration(nanoseconds(a), nanoseconds(b))
  _ → nanoseconds(a)
",
        inputs: &[
            "[4,-7,0]",
            "[0,9223372036854,0]",
            "[0,9223372036855,0]",
            "[0,-9223372036854,0]",
            "[0,-9223372036855,0]",
            "[1,9223372036,0]",
            "[1,9223372037,0]",
            "[1,-9223372036,0]",
            "[1,-9223372037,0]",
            "[2,9223372036854775806,1]",
            "[2,9223372036854775807,1]",
            "[2,-9223372036854775808,-1]",
            "[2,5,0]",
            "[3,-9223372036854775807,1]",
            "[3,-9223372036854775808,1]",
            "[3,0,-9223372036854775808]",
            "[3,5,7]",
        ],
        log: "",
    },
    Program {
        name: "instants",
        body: "main(a, b) : Int × Int → ⟨from: Instant ∥ all: Seq Instant ∥ gap: Duration ∥ some: Option Instant ∥ same: (Bool, Bool, Bool)⟩ ←
  start ← monotonicNow()
  x ← after(start, nanoseconds(a))
  y ← after(start, nanoseconds(b))
  _ ← printOrFail(if reached(x, y) then \"reached\" else \"before\")
  z ← after(x, nanoseconds(1))
  ⟨from: start ∥ all: [x, y, z] ∥ gap: since(x, y) ∥ some: if reached(y, z) then Some(z) else None ∥
   same: (x = y, [x] = [y], Some(z) ≠ Some(y))⟩
",
        inputs: &[
            "[3,5]",
            "[5,3]",
            "[4,4]",
            "[4,5]",
            "[-3,9223372036854775807]",
            "[9223372036854775807,0]",
            "[-9223372036854775808,0]",
            "[-9223372036854775808,1]",
        ],
        log: "m",
    },
    // Two loops over the same items would run as one, and `step` is called
    // twice with the same body.
    Program {
        name: "loops",
        body: "main(xs) : Seq Int → (Int, Seq Int, Int) ←
  start ← monotonicNow()
  slow ← map(x ↦ step(x), xs)
  total ← fold((t, x) ↦ t + step(x), 0, slow)
  _ ← sleep(nanoseconds(total))
  halves ← map(x ↦ quotient(12, x), slow)
  _ ← printOrFail(\"halved\")
  twice ← map(x ↦ x × 2, halves)
  (total, twice, asNanoseconds(since(monotonicNow(), start)))

step(x) : Int → Int ←
  _ ← sleep(nanoseconds(x))
  _ ← printOrFail(f\"slept {x}\")
  x + 1
",
        inputs: &["[[1,2]]", "[[]]", "[[3,-1,2]]", "[[-1]]", "[[4,3,2,1,0]]"],
        log: "ms1ws2ws2ws3ws7wm",
    },
    // Durations in a text, alone and inside other values.
    Program {
        name: "text",
        body: "main(a, b) : Int × Int → String ←
  start ← monotonicNow()
  _ ← sleep(nanoseconds(a))
  d ← since(monotonicNow(), start)
  e ← nanoseconds(b)
  _ ← printOrFail(f\"{d} and {e}\")
  _ ← printOrFail(f\"{[d, e]} {Some(e)} {(d, 1)} {⟨wait: e ∥ name: \"x\"⟩}\")
  f\"{e}\"
",
        inputs: &["[5,12]", "[0,-9223372036854775808]", "[1,9223372036854775807]"],
        log: "ms5m",
    },
    // The clock leaves its range while the program runs, for every input.
    Program {
        name: "far",
        body: "main(n, until) : Int × Bool → Int ←
  start ← monotonicNow()
  last ← fold((i, _) ↦ far(i), 0, [1, 2, 3])
  _ ← printOrFail(f\"slept {last}\")
  _ ← if until then sleepUntil(after(start, nanoseconds(n))) else ()
  asNanoseconds(since(monotonicNow(), start))

far(i) : Int → Int ←
  _ ← sleep(nanoseconds(9223372036854775807))
  i + 1
",
        inputs: &["[0,false]", "[0,true]", "[9223372036854775807,true]"],
        log: "ms9223372036854775807s9223372036854775807s9223372036854775807wm",
    },
    // Each clock on its own, in an order that a grant can interrupt.
    Program {
        name: "clocks",
        body: "main(n) : Int → (Int, Int) ←
  _ ← printOrFail(\"start\")
  before ← if n > 0 then unixNanoseconds(wallNow()) else 0
  _ ← if n > 1 then sleep(nanoseconds(n)) else ()
  at ← if n > 2 then asNanoseconds(since(monotonicNow(), monotonicNow())) else 0
  (before, at)
",
        inputs: &["3", "0", "1", "2"],
        log: "wrs3mm",
    },
];

/// When the monotonic clock starts, and what each reading adds. A clock that
/// runs backwards is a failure of the host.
const STARTS: [&str; 4] = ["100 999999999 0", "0 0 3", "5 0 -1", "9223372036 0 1"];
const WALL: &str = "1766443200 123456789";
const GRANTS: [&str; 4] = ["--stdout", "--clock-monotonic", "--timer", "--clock-wall"];

/// Run on a faked clock. Return the output and what the clock saw, without the
/// last writes, which are the result in as many pieces as the writer likes.
fn on(
    clock: &FakeClock,
    tools: &Path,
    start: &str,
    mut command: Command,
    input: &str,
) -> (Output, String) {
    clock.set(&mut command, WALL);
    command.env("FAKE_MONOTONIC", start);
    let output = call(&mut command, tools, input);
    (output, clock.log().trim_end_matches('w').to_owned())
}

fn command(program: &Path, source: Option<&Path>, flags: &[&str]) -> Command {
    let mut command = Command::new(program);
    if let Some(source) = source {
        command.arg("run").arg(source).arg("-");
    }
    command.args(flags);
    command
}

/// One program, built, beside its source.
struct Built {
    source: std::path::PathBuf,
    binary: std::path::PathBuf,
}

impl Built {
    fn new(root: &Path, engine: &str, name: &str, body: &str, build: Build<'_>) -> Self {
        let source = root.join(format!("{engine}-clock-{name}.tes"));
        let binary = root.join(format!("{engine}-clock-{name}"));
        fs::write(&source, format!("{CLOCK}\n{body}")).unwrap();
        success(&build(&source, &binary).output().unwrap());
        Self { source, binary }
    }

    fn runs(&self, flags: &[&str]) -> [Command; 2] {
        [
            command(Path::new(TESSERA), Some(&self.source), flags),
            command(&self.binary, None, flags),
        ]
    }
}

type Build<'a> = &'a (dyn Fn(&Path, &Path) -> Command + Sync);

/// The message without the `line N: ` that stock builds put before it, and the
/// class, operation and message of a report in JSON.
fn failure(output: &Output) -> String {
    let text = String::from_utf8(output.stderr.clone()).unwrap();
    if let Ok(report) = serde_json::from_str::<serde_json::Value>(&text) {
        let regressed = report["message"] == "system monotonic clock regressed";
        return ["class", "operation", "message"]
            // Stock builds name the call here, not the clock (bn-382g0).
            .map(|field| match field {
                "operation" if regressed => String::new(),
                field => report[field].to_string(),
            })
            .join(" ");
    }
    let rest = text
        .strip_prefix("line ")
        .and_then(|rest| rest.split_once(": "));
    rest.map_or(text.as_str(), |(_, rest)| rest).to_owned()
}

/// Every program on every clock. `exact` compares whole reports, which differ
/// between `tessera run` and stock builds in how they name a line.
fn verify(root: &Path, engine: &str, tools: &Path, build: Build<'_>, exact: bool) {
    let check = &|program: &Program| {
        let name = program.name;
        let root = &root.join(format!("{engine}-{name}"));
        fs::create_dir(root).unwrap();
        let clock = FakeClock::new(root);
        let built = Built::new(root, engine, name, program.body, build);
        let on = |start: &str, command, input: &str| on(&clock, tools, start, command, input);
        for start in STARTS {
            for input in program.inputs {
                // The text of a failure does not depend on the start.
                for json in [true, false] {
                    if !json && start != STARTS[0] {
                        continue;
                    }
                    let flags = [&GRANTS[..], if json { &["--json"] } else { &[] }].concat();
                    let [run, native] = built.runs(&flags);
                    let expected = on(start, run, input);
                    let actual = on(start, native, input);
                    let at = format!("{engine} {name} {input} from {start}");
                    if exact {
                        assert_eq!(actual, expected, "{at}");
                        continue;
                    }
                    let parts = |(output, log): &(Output, String)| {
                        let shown = String::from_utf8(output.stdout.clone()).unwrap();
                        (output.status.code(), shown, failure(output), log.clone())
                    };
                    assert_eq!(parts(&actual), parts(&expected), "{at}");
                }
            }
        }
        // A program that does not use this clock leaves no such log.
        for command in built.runs(&GRANTS) {
            let (output, log) = on(STARTS[0], command, program.inputs[0]);
            assert_eq!(output.status.success(), name != "far", "{output:?}");
            assert_eq!(log, program.log, "{engine} {name}");
        }
    };
    std::thread::scope(|scope| {
        for program in PROGRAMS {
            scope.spawn(move || check(program));
        }
    });
}

pub fn verify_packaged(root: &Path, backend: &str, tools: &Path, build: Build<'_>) {
    let build = |source: &Path, binary: &Path| {
        let mut command = build(source, binary);
        command.arg("--native-effects");
        command
    };
    verify(root, backend, tools, &build, true);
}

pub fn verify_stock(root: &Path, tools: &Path) {
    let build = |source: &Path, binary: &Path| {
        let mut command = Command::new(TESSERA);
        command
            .args(["build", "--backend", "rust"])
            .arg(source)
            .arg("-o")
            .arg(binary);
        command
    };
    verify(root, "stock", tools, &build, false);
}

/// The failures that the comparison above must have reached, by their text.
pub fn verify_reports(root: &Path, backend: &str, tools: &Path, build: Build<'_>) {
    let clock = FakeClock::new(root);
    let body = PROGRAMS[0].body;
    let build = |source: &Path, binary: &Path| {
        let mut command = build(source, binary);
        command.arg("--native-effects");
        command
    };
    let built = Built::new(root, backend, "reports", body, &build);
    const OVERFLOW: &str = "signed time nanoseconds overflow\n";
    for (start, input, grants, code, message) in [
        (STARTS[0], "[5,12]", &GRANTS[..], 0, ""),
        (
            STARTS[0],
            "[-1,5]",
            &GRANTS,
            1,
            "sleep duration is negative\n",
        ),
        (
            STARTS[2],
            "[0,0]",
            &GRANTS,
            1,
            "system monotonic clock regressed\n",
        ),
        // The deadline is out of range, not the clock.
        (
            "0 0 9223372036854775807",
            "[1,9223372036854775807]",
            &GRANTS,
            1,
            OVERFLOW,
        ),
        // The grant is checked before the duration.
        (
            STARTS[0],
            "[-1,5]",
            &["--stdout", "--clock-monotonic"],
            1,
            "sleep: Denied\n",
        ),
        (
            STARTS[0],
            "[5,12]",
            &["--stdout", "--timer"],
            1,
            "monotonicNow: Denied\n",
        ),
        (
            STARTS[0],
            "[5,12]",
            &["--stdout"],
            1,
            "no provider bound for time.monotonic\n",
        ),
        (
            STARTS[0],
            "[5,12]",
            &["--timer"],
            1,
            "no provider bound for io.stdout\n",
        ),
    ] {
        for command in built.runs(grants) {
            let (output, _) = on(&clock, tools, start, command, input);
            let found = String::from_utf8(output.stderr).unwrap();
            assert_eq!(
                (output.status.code(), found.as_str()),
                (Some(code), message),
                "{backend} {input} {grants:?}"
            );
        }
    }

    // The real clock never ends a sleep early. How late it does is not tested.
    let delay = Duration::from_millis(30);
    let input = format!("[{0},{1}]", delay.as_nanos(), 2 * delay.as_nanos());
    for command in &mut built.runs(&GRANTS)[1..] {
        let before = Instant::now();
        let output = call(command, tools, &input);
        let outside = before.elapsed();
        success(&output);
        let text = String::from_utf8(output.stdout).unwrap();
        let numbers = text.split(|c: char| !c.is_ascii_digit());
        let numbers: Vec<u128> = numbers.filter_map(|n| n.parse().ok()).collect();
        assert!(numbers[0] >= delay.as_nanos(), "{text}");
        assert!(numbers[1] >= 2 * delay.as_nanos(), "{text}");
        assert!(outside >= 2 * delay, "{outside:?}");
    }
}

/// Every set of grants, for programs that need some of them, and the limits
/// that a package sets.
pub fn verify_grants(root: &Path, backend: &str, tools: &Path, build: Build<'_>) {
    let clock = FakeClock::new(root);
    let effects = |source: &Path, binary: &Path| {
        let mut command = build(source, binary);
        command.arg("--native-effects");
        command
    };
    let clocks = PROGRAMS.last().unwrap().body;
    let sleeps = "main(n) : Int → Unit ← sleep(nanoseconds(n))\n";
    let reads = "main(n) : Int → Bool ← reached(monotonicNow(), monotonicNow())\n";
    let wall = "main(n) : Int → Int ← unixNanoseconds(wallNow())\n";
    let prints = "main(n) : Int → Duration ←
  _ ← printOrFail(\"line\")
  nanoseconds(n)
";
    let compare = |built: &Built, flags: &[&str], input: &str| {
        for json in [true, false] {
            if !json && input == "-1" {
                continue; // `verify_reports` has this text.
            }
            let flags = [flags, if json { &["--json"] } else { &[] }].concat();
            let [run, native] = built.runs(&flags);
            let expected = on(&clock, tools, STARTS[0], run, input);
            let actual = on(&clock, tools, STARTS[0], native, input);
            assert_eq!(
                actual, expected,
                "{backend} {:?} {flags:?} {input}",
                built.source
            );
        }
    };
    for (name, body) in [
        ("all", clocks),
        ("sleeps", sleeps),
        ("reads", reads),
        ("wall", wall),
        ("prints", prints),
    ] {
        let built = Built::new(root, backend, &format!("grants-{name}"), body, &effects);
        for set in 0..1 << GRANTS.len() {
            let flags: Vec<_> = (GRANTS.iter().enumerate())
                .filter(|(at, _)| set >> at & 1 != 0)
                .map(|(_, flag)| *flag)
                .collect();
            for input in ["3", "-1"] {
                compare(&built, &flags, input);
            }
        }
        compare(&built, &[], "[1");
        for flag in &GRANTS[1..] {
            compare(&built, &["--stdout", flag, "--stderr", flag], "3");
        }
    }

    for (name, granted) in [
        ("none", ""),
        ("clock", "monotonic_clock = true\n"),
        ("timer", "timer = true\n"),
        (
            "every",
            "monotonic_clock = true\ntimer = true\nwall_clock = true\n",
        ),
    ] {
        let package = root.join(format!("{backend}-clock-ceiling-{name}"));
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("src/main.tes"),
            format!("{CLOCK}\n{}", PROGRAMS[0].body),
        )
        .unwrap();
        let manifest = "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = true\n";
        fs::write(package.join("tessera.toml"), manifest.to_owned() + granted).unwrap();
        let binary = root.join(format!("{backend}-clock-ceiling-{name}-app"));
        success(&effects(&package, &binary).output().unwrap());
        let built = Built {
            source: package,
            binary,
        };
        for flags in [&GRANTS[..], &["--stdout", "--timer"], &["--stdout"]] {
            compare(&built, flags, "[5,12]");
        }
        let [_, native] = built.runs(&GRANTS);
        let (output, _) = on(&clock, tools, STARTS[0], native, "[5,12]");
        assert_eq!(output.status.success(), name == "every", "{output:?}");
    }
}

/// Durations on either side of an entry, and in every layout between them.
/// Stock builds take no Duration argument.
pub fn verify_values(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let arguments = "use std.time as t
use std.seq as seq

main(d, o, xs) : Duration × Option Duration × Seq Duration → ⟨d: Duration ∥ pair: (Duration, Int) ∥ o: Option Duration ∥ twice: Seq Duration ∥ kept: Seq Duration ∥ total: Duration ∥ rows: Seq (String, Duration) ∥ same: Bool⟩ ←
  ⟨d: d ∥ pair: (t.subtractDuration(d, t.nanoseconds(1)), t.asNanoseconds(d)) ∥ o: o ∥
   twice: map(x ↦ t.addDuration(x, x), xs) ∥ kept: filter(x ↦ x ≠ d, seq.append(xs, [d])) ∥
   total: fold((a, x) ↦ t.addDuration(a, x), t.nanoseconds(0), xs) ∥
   rows: map(x ↦ (\"x\", x), xs) ∥ same: o = Some(d)⟩
";
    let limits = &[
        "[5,null,[1,2,3]]",
        "[5,{\"some\":5},[5,-5]]",
        "[-9223372036854775808,null,[]]",
        "[9223372036854775807,{\"some\":0},[]]",
        "[0,null,[4611686018427387904]]",
        "[0,null,[4611686018427387903,4611686018427387903,4611686018427387903]]",
        "[9223372036854775808,null,[]]",
        "[1.5,null,[]]",
        "[1,2,[]]",
        "[1,null,[null]]",
        "[1,null,[true]]",
    ][..];
    let alone = "main(d) : Duration → Duration ← d\n";
    let inputs = &["[0]", "-5", "[\"1\"]", "[]"][..];
    flat::compare(
        root,
        backend,
        tools,
        build,
        &[(("clock-alone", alone, inputs), false)],
    );
    let effects = |backend: &str, source: &Path, binary: &Path, tools: &Path| {
        let mut command = build(backend, source, binary, tools);
        command.arg("--native-effects");
        command
    };
    let cases = [(("clock-arguments", arguments, limits), false)];
    flat::compare(root, backend, tools, &effects, &cases);

    // No text stands for an instant of another process.
    let instant = "main(n, i) : Int × Instant → Int ← n\n";
    let build = |source: &Path, binary: &Path| build(backend, source, binary, tools);
    let built = Built::new(root, backend, "instant", instant, &build);
    for input in ["[1,0]", "[1,null]", "[1]"] {
        let [run, native] = built.runs(&[]).map(|mut run| call(&mut run, tools, input));
        assert_eq!(native, run, "{input}");
        assert_eq!(native.status.code(), Some(1), "{input}");
    }

    let missing = "does not advertise Duration and Instant at the entry";
    let items = "main(ds) : Seq Duration → Int ← length(ds)\n";
    // Each of these has the kind in its result only.
    let given = "use std.time as t\nmain(n) : Int → Duration ← t.seconds(n)\n";
    let read = "use std.time as t\nmain(n) : Int → Instant ← t.monotonicNow()\n";
    let inside = "use std.time as t\nmain(n) : Int → Seq Duration ← [t.seconds(n)]\n";
    let programs = [
        ("alone", alone, "", missing),
        ("items", items, "", missing),
        ("given", given, "native-effects", missing),
        ("read", read, "native-effects", missing),
        ("inside", inside, "native-effects", missing),
        ("unused", "main(n) : Int → Int ← n\n", "", ""),
    ];
    bytes::older_package(root, backend, tools, "duration-values", &programs);
}
