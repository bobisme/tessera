//! `formatTimestamp` in packaged native programs (bn-3cwgq).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, backends, call, each, limited, text};
use std::path::Path;

const UTC: &str = "fixed-offset-v1";

#[test]
fn times_zones_and_refusals_match_the_interpreter() {
    let packaged = Packaged::new();
    let one = "use std.time (formatTimestamp, fromUnixNanoseconds)
main(n, zone, rules) : Int × String × String → String ←
  formatTimestamp(fromUnixNanoseconds(n), zone, rules)
";
    let mut inputs = Vec::new();
    for time in [
        0,
        -1,
        i64::MIN,
        i64::MAX,
        951_782_400_000_000_000,
        1_709_251_199_999_999_999,
        -2_203_891_200_000_000_001,
    ] {
        for zone in ["UTC", "+00:00", "+14:00", "-23:59", "+05:30"] {
            inputs.push(serde_json::json!([time, zone, UTC]).to_string());
        }
    }
    for (zone, rules) in [
        ("", UTC),
        ("utc", UTC),
        ("Z", UTC),
        ("-00:00", UTC),
        ("+24:00", UTC),
        ("+01:60", UTC),
        ("+1:000", UTC),
        ("+é:00", UTC),
        ("UTC", "latest"),
        ("UTC", ""),
        // The rules are checked first.
        ("", "latest"),
    ] {
        inputs.push(serde_json::json!([5, zone, rules]).to_string());
    }
    // The texts are kept by collections, captured by a function and dropped.
    let many = "use std.time (formatTimestamp, fromUnixNanoseconds)
show(zone, n) ← formatTimestamp(fromUnixNanoseconds(n), zone, \"fixed-offset-v1\")
main(times, zone) : Seq Int × String → (Seq String, Map String Int, Int, String) ←
  all ← map(show(zone), times)
  last ← fold((kept, n) ↦ if n > 0 then show(zone, n) else kept, zone, times)
  (all, mapFromEntries(map(n ↦ (show(\"UTC\", n), n), times)), sum(map(n ↦ length(show(zone, n)), times)), last)
";
    let cases = [
        ("one", one, inputs),
        (
            "many",
            many,
            vec![
                r#"[[0,-1,86400000000000,3],"+01:00"]"#.into(),
                r#"[[],"nowhere"]"#.into(),
                r#"[[1,2],"nowhere"]"#.into(),
            ],
        ),
    ];
    each(&cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        let program = Program {
            // Time is a host module, also where nothing asks a clock.
            effects: true,
            ..packaged.program(name, source)
        };
        packaged.compare(&program, &inputs);
    });
}

/// Only the measured time may differ from `run`.
#[test]
fn a_program_with_clocks_formats_its_time() {
    let packaged = Packaged::new();
    let program = Program {
        source: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/time/deadline.tes"),
        effects: true,
        ..packaged.program("deadline", "")
    };
    let output = |command: &mut std::process::Command, input: &str| {
        let flags = ["--clock-wall", "--clock-monotonic", "--timer"];
        let output = call(command.args(flags), input);
        assert!(output.status.success(), "{output:?}");
        let shown = text(&output.stdout).to_owned();
        let (before, rest) = shown.split_once("elapsed: ").unwrap();
        let (elapsed, after) = rest.split_once(", ").unwrap();
        assert!(elapsed.parse::<i64>().unwrap() >= 1_000_000_000, "{shown}");
        (before.to_owned(), after.to_owned())
    };
    let tessera = Path::new(env!("CARGO_BIN_EXE_tessera"));
    let mut run = limited(tessera);
    let expected = output(run.arg("run").arg(&program.source).arg("-"), "[false]");
    assert_eq!(
        expected.1.trim(),
        "wall: \"1970-01-01T00:00:00.000000000Z\"⟩"
    );
    for backend in backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        assert_eq!(output(&mut limited(&binary), "[false]"), expected);
        let (_, now) = output(&mut limited(&binary), "[true]");
        assert!(
            now.starts_with("wall: \"20") && now.trim().ends_with("Z\"⟩"),
            "{now}"
        );
    }
}

/// Arithmetic on times needs neither a host nor the launcher for effects (bn-ox7c5).
/// A clock and `formatTimestamp` do.
#[test]
fn arithmetic_on_times_needs_no_provider() {
    let packaged = Packaged::new();
    let most = i64::MAX;
    let uses = "use std.time as time\n";
    let pairs = [
        (1, 2),
        (most, 1),
        (1, most),
        (-1, 0),
        (9_223_372_037, 0),
        (i64::MIN, 1),
    ];
    let pairs = pairs.map(|(a, b)| format!("[{a},{b}]"));
    let lists = ["[[]]", "[[1,2]]", "[[1,9223372037,2]]"].map(str::to_owned);
    let rows = [
        "[[]]".to_owned(),
        r#"[[{"at":1,"took":2}]]"#.to_owned(),
        format!(r#"[[{{"at":1,"took":{most}}}]]"#),
    ];
    let programs = [
        (
            "units",
            "main(a: Int, b: Int) → Seq Int ← map(d ↦ time.asNanoseconds(d), [time.nanoseconds(a), time.milliseconds(b), time.seconds(a)])\n",
            &pairs[..],
        ),
        (
            "sums",
            "main(a: Int, b: Int) → Int ← time.asNanoseconds(time.addDuration(time.nanoseconds(a), time.subtractDuration(time.nanoseconds(b), time.seconds(1))))\n",
            &pairs,
        ),
        (
            "stamps",
            "main(a: Int, b: Int) → (Int, String) ← (time.unixNanoseconds(time.fromUnixNanoseconds(a)), f\"{b}\")\n",
            &pairs,
        ),
        (
            "result",
            "main(a: Int, b: Int) → Result Int String ←\n  d ← time.seconds(a)\n  if time.asNanoseconds(d) > b then Ok(a) else Err(\"short\")\n",
            &pairs,
        ),
        (
            "lists",
            "main(xs: Seq Int) → (Seq Int, Int) ← (map(x ↦ time.asNanoseconds(time.seconds(x)), xs), time.asNanoseconds(fold((d, x) ↦ time.addDuration(d, time.nanoseconds(x)), time.seconds(0), xs)))\n",
            &lists,
        ),
        (
            "rows",
            "type Row ← ⟨at: Timestamp ∥ took: Duration⟩\nmain(rows: Seq Row) → Seq Row ← map(r ↦ ⟨at: r.at ∥ took: time.addDuration(r.took, r.took)⟩, rows)\n",
            &rows,
        ),
    ];
    each(&programs, |(name, main, inputs)| {
        let program = packaged.program(name, &format!("{uses}{main}"));
        let inputs: Vec<_> = inputs.iter().map(|input| ("", &**input)).collect();
        let runs = packaged.compare(&program, &inputs);
        assert!(runs.iter().any(|run| run.status.success()), "{name}");
    });
    for (name, main, launcher) in [
        ("plain", programs[0].1, "native-launcher-v1"),
        (
            "clock",
            "main(a: Int) → Bool ← time.unixNanoseconds(time.wallNow()) > a\n",
            "native-provider-v1",
        ),
        (
            "text",
            "main(a: Int) → String ← time.formatTimestamp(time.fromUnixNanoseconds(a), \"UTC\", \"fixed-offset-v1\")\n",
            "native-provider-v1",
        ),
    ] {
        let mut program = packaged.program(name, &format!("{uses}{main}"));
        program.flags = &["--dependency-inventory"];
        let (built, _) = packaged.build(&program, "cranelift");
        assert!(built.status.success(), "{name}: {built:?}");
        let inventory: serde_json::Value = serde_json::from_slice(&built.stdout).unwrap();
        assert_eq!(inventory["launcher"], launcher, "{name}");
    }
}
