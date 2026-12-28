//! How many tasks a scope can start: any number, but at most 256 at a time.
//! `tessera run`, stock and packaged builds must agree.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/same_clock.rs"]
mod same_clock;

use same_clock::{
    GRANTS, SLOW, STILL, Shipped,
    packaged::{self, Packaged, diagnostic, text},
    slowly,
};

const LIMIT: &str = "task scope permits at most 256 tasks at a time; \
                     one that has ended counts until its ticket is joined";
const JOINED: &str = "task ticket belongs to a different scope or has already been joined";

#[test]
fn a_loop_can_start_any_number_of_tasks() {
    let packaged = Packaged::new();
    let source = include_str!("fixtures/tasks/spawn-loops.tes");
    let mut program = packaged.program("spawn-loops", source);
    program.flags = &["--native-tasks"];
    let cases = [
        ("dropped", 100_000, 100_000),
        ("named", 2_000, 2_000),
        ("branches", 2_000, 2_000),
        ("mapped", 2_000, 2_000),
        ("joined", 2_000, 3_998_000),
        ("joined later", 2_000, 4_002_000),
        ("cancelled", 2_000, 0),
        ("patient", 2_000, 4_000_042),
    ];
    let inputs = cases.map(|(which, count, _)| format!("[{which:?},{count}]"));
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&program, &inputs);
    for (run, (which, _, expected)) in runs.iter().zip(cases) {
        let shown = format!("⟨result: {expected}⟩\n");
        assert_eq!(text(&run.stdout), shown, "{which}: {run:?}");
    }
}

#[test]
fn a_scope_has_at_most_256_tasks_at_a_time() {
    let packaged = Packaged::new();
    let source = include_str!("fixtures/tasks/spawn-limits.tes");
    let mut program = packaged.program("spawn-limits", source);
    program.flags = &["--native-tasks"];
    let cases = [
        ("kept", 256, None),
        ("kept", 257, Some(LIMIT)),
        ("running", 256, None),
        ("running", 257, Some(LIMIT)),
        ("twice", 0, Some(JOINED)),
        ("twice", 1_000, Some(JOINED)),
        ("outer", 0, Some(JOINED)),
        ("outer", 3, Some(JOINED)),
        ("beside", 1, Some(JOINED)),
    ];
    let inputs = cases.map(|(which, count, _)| format!("[{which:?},{count}]"));
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&program, &inputs);
    for (run, (which, count, message)) in runs.iter().zip(cases) {
        match message {
            None => assert_eq!(text(&run.stdout), format!("⟨result: {count}⟩\n"), "{which}"),
            Some(message) => {
                let failure = diagnostic(run);
                let shown = failure["message"].as_str().unwrap();
                assert!(shown.starts_with(message), "{which} {count}: {shown}");
            }
        }
    }
}

/// Brackets hold tickets, their releases join, cancel and start tasks, and other
/// tasks still release something while the scope forgets those that have ended.
#[test]
fn a_scope_forgets_tasks_beside_brackets() {
    let packaged = Packaged::new();
    let source = include_str!("fixtures/tasks/spawn-releases.tes");
    let program = Shipped::new(&packaged, "spawn-releases", source);
    let cases = [
        ("releases", "⟨result: 300⟩".to_owned()),
        ("in a release", "many ok,released 600 1 600,⟨result: 33⟩".into()),
        (
            "after a failure",
            "many failed,released 600 1 600,division by zero [task root]".into(),
        ),
        (
            "beside",
            "a cancelled,b cancelled,c ok,a released,joined a 600,b released,c released,⟨result: 2600⟩".into(),
        ),
        (
            "expired",
            "late true,a cancelled,a released,⟨result: 1200⟩".into(),
        ),
        (
            "failing",
            "many cancelled,released 600 1 600,division by zero [task root/0]".into(),
        ),
        ("twice", format!("{JOINED} [task root]")),
        ("held only", "joined 7,⟨result: 600⟩".into()),
        (
            "expired twice",
            format!("late true,a cancelled,a released,{JOINED} [task root]"),
        ),
    ];
    packaged::each(&cases, |(which, expected)| {
        let input = format!("[{which:?},600]");
        let run = program.compare(STILL, &input, &GRANTS);
        let shown = (run.stdout + &run.stderr).trim_end().replace('\n', ",");
        assert_eq!(shown, *expected, "{which}");
        program.compare(STILL, &input, &[&GRANTS[..], &["--json"]].concat());
    });
}

/// SIGTERM comes at each moment of the same programs, and again while something
/// is released. Every engine stops at the same place.
#[test]
fn a_scope_that_forgets_tasks_can_be_stopped() {
    let packaged = Packaged::new();
    let source = include_str!("fixtures/tasks/spawn-releases.tes");
    let mut program = Shipped::new(&packaged, "spawn-stops", &slowly(source));
    (program.merged, program.unit) = (true, SLOW);
    let cases = ["releases", "in a release", "beside", "expired", "failing"];
    let moments: Vec<_> = (cases.iter())
        .flat_map(|which| (0..12).map(move |stop| (which, stop)))
        .collect();
    let stops = packaged::spread(&moments, 8, |&(which, stop)| {
        let input = format!("[{which:?},300]");
        let runs = [&[stop][..], &[stop, stop + 2], &[stop, stop + 2, stop + 3]]
            .map(|signals| program.compare_stopped(&input, signals));
        let released = runs[0].stdout.matches("released").count();
        [usize::from(runs[0].stopped), released]
    });
    let stopped: usize = stops.iter().map(|[stopped, _]| stopped).sum();
    let released: usize = stops.iter().map(|[_, released]| released).sum();
    assert!(stopped > 20 && released > 20, "{stopped} {released}");
}

/// A failure at the call of an array function names its places in lines behind the
/// message. Tasks and the other failures of the scope come before them, also if a
/// message has line breaks of its own, and a failure of a cleanup has no such lines.
#[test]
fn the_places_of_a_failure_come_last() {
    let packaged = Packaged::new();
    let source = r#"
use std.io
use std.task
two(xs: Vec Int 2) → Int ← sum(xs)
text(n: Int) → Result Int String ← Err(f"line {n}\n  declaration: no")
fail(kind: Int, xs: Vec Int _) → Int ←
  match kind
    0 → two(xs)
    1 → quotient(1, kind - 1)
    _ → must(text(kind))
release(kind, xs, name, outcome) ←
  _ ← io.printOrFail("release")
  io.printOrFail(f"{fail(kind, xs)}")
wait(name: String) → Int ←
  _ ← task.yield()
  1
run(first, second, xs, unit) ←
  _ ← task.spawn(unit ↦ fail(first, xs), [])
  task.bracket("a", wait, release(second, xs))
main(which: String, first: Int, second: Int, xs: Vec Int _) → Int ←
  match which
    "scope" → task.scope(run(first, second, xs))
    "both" → task.both(unit ↦ 1, unit ↦ fail(first, xs), []).1
    _ → task.bracket("a", x ↦ fail(first, xs), release(second, xs))
"#;
    let mut program = packaged.program("places-last", source);
    (program.effects, program.stock) = (true, false);
    let kinds = (0..3).flat_map(|first| (0..3).map(move |second| (first, second)));
    let cases: Vec<_> = kinds
        .flat_map(|pair| ["scope", "both", "bracket"].map(|which| (which, pair)))
        .collect();
    let inputs: Vec<_> = (cases.iter())
        .map(|(which, (first, second))| format!("[{which:?},{first},{second},[1,2,3]]"))
        .collect();
    let inputs: Vec<_> = inputs.iter().map(|input| ("", &**input)).collect();
    let runs = packaged.compare(&program, &inputs);
    let mut shown = 0;
    for (run, (which, (first, second))) in runs.iter().zip(&cases) {
        let report = diagnostic(run);
        let message = report["message"].as_str().unwrap();
        let places = message.contains(".tes:");
        assert_eq!(places, *first == 0, "{which} {first} {second}: {message}");
        if (*which, *first) == ("scope", 0) {
            let task = message.find(" [task root/0]").unwrap();
            let other = message.find("\nsecondary task failure at root (").unwrap();
            let place = message.rfind("\n  declaration: ").unwrap();
            assert!(task < other && other < place, "{message}");
            shown += 1;
        }
    }
    assert_eq!(shown, 3);
}
