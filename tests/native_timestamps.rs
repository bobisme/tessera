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
