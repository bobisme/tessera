#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};
use tessera::{
    FailureClass,
    modules::{
        Capability, ClockDomain, Duration, EffectBindings, EffectGrants, EffectProvider, Instant,
        Project, ProviderError, Timestamp, VirtualClock, VirtualProvider,
    },
    random::{Key, SimulationStreams},
};

const DEADLINE: &str = include_str!("fixtures/time/deadline.tes");
const RANDOM_CLOCK: &str = include_str!("fixtures/time/random-clock.tes");

fn fixture(source: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    fs::write(&entry, source).unwrap();
    (dir, entry)
}

fn cli(entry: &Path, cmd: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(cmd)
        .arg(entry)
        .args(args)
        .output()
        .unwrap()
}

fn successful(output: std::process::Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn failed(output: std::process::Output) -> serde_json::Value {
    assert!(!output.status.success(), "{:?}", output.stdout);
    serde_json::from_slice(&output.stderr).unwrap()
}

fn clock(wall: i64) -> VirtualClock {
    VirtualClock::new(Timestamp::from_unix_nanos(wall))
}

fn all_grants() -> EffectGrants {
    EffectGrants::default()
        .monotonic_clock()
        .wall_clock()
        .timer()
}

#[test]
fn clock_sample_captured_by_a_lambda_survives_timer_advance() {
    let (_dir, entry) = fixture(
        "\
use std as s
main() → ⟨before: Int ∥ after: Int⟩ ←
  start ← s.time.monotonicNow()
  elapsed ← () ↦ s.time.asNanoseconds(s.time.since(s.time.monotonicNow(), start))
  before ← elapsed()
  _ ← s.time.sleepUntil(s.time.after(start, s.time.seconds(1)))
  ⟨before: before ∥ after: elapsed()⟩
",
    );
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = VirtualProvider::default().with_clock(clock(42));
    let grants = EffectGrants::default().monotonic_clock().timer();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let (result, _) = plan.run("", false, &mut bindings).unwrap();
    assert_eq!(result, "⟨before: 0, after: 1000000000⟩");
}

#[test]
fn system_seed_and_time_grants_compose_without_provider_fallback() {
    let (_dir, entry) = fixture(RANDOM_CLOCK);
    let output = successful(cli(
        &entry,
        "run",
        &[
            "--timer",
            "--random-system",
            "--clock-wall",
            "--stdout",
            "--clock-monotonic",
        ],
    ));
    assert!(
        output.starts_with("started\n⟨seeded: true, reached: true, wall: Timestamp("),
        "{output}"
    );
    for (flags, operation) in [
        (&["--stdout", "--random-system"][..], "time.monotonic"),
        (
            &["--stdout", "--clock-monotonic", "--timer", "--clock-wall"][..],
            "random.system",
        ),
    ] {
        let args = ["nonexistent-input", "--json"]
            .into_iter()
            .chain(flags.iter().copied())
            .collect::<Vec<_>>();
        let output = cli(&entry, "inspect", &args);
        assert!(output.stdout.is_empty(), "{output:?}");
        let error = failed(output);
        assert_eq!(error["class"], "missing_provider");
        assert_eq!(error["operation"], operation);
    }

    let linked = Project::load(entry.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let clocks = all_grants().stdout();
    let both = clocks.clone().random_system();
    let mut provider = VirtualProvider::default()
        .with_clock(clock(42))
        .with_seed_provider(SimulationStreams::new(&Key::new(7)).seed_provider());
    let denied = plan
        .run(
            "",
            false,
            &mut EffectBindings::new(&mut provider, &both, &both, &clocks),
        )
        .unwrap();
    assert_eq!(
        denied.0,
        "⟨seeded: false, reached: true, wall: Timestamp(42ns)⟩"
    );
    let allowed = plan
        .run(
            "",
            false,
            &mut EffectBindings::new(&mut provider, &both, &both, &both),
        )
        .unwrap();
    assert_eq!(
        allowed.0,
        "⟨seeded: true, reached: true, wall: Timestamp(42ns)⟩"
    );
}

struct WallJump {
    clock: VirtualClock,
    to: i64,
}

impl EffectProvider for WallJump {
    fn supports(&self, capability: Capability) -> bool {
        matches!(
            capability,
            Capability::MonotonicClock | Capability::WallClock | Capability::Timer
        )
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.clock.monotonic_now())
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.clock.set_wall(Timestamp::from_unix_nanos(self.to));
        Ok(self.clock.wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        Ok(self.clock.sleep(duration)?)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        Ok(self.clock.sleep_until(deadline)?)
    }
}

#[test]
fn wall_jumps_in_either_direction_leave_monotonic_deadlines_unchanged() {
    let (_dir, entry) = fixture(DEADLINE);
    let project = Project::load(entry.to_str().unwrap()).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let explain = plan.explain();
    for capability in ["time.monotonic", "time.wall", "time.timer"] {
        assert!(explain.contains(&format!("[{capability}]")), "{explain}");
    }
    let grants = all_grants();
    for to in [i64::MIN, i64::MAX] {
        let world = || WallJump {
            clock: clock(0),
            to,
        };
        let mut optimized = world();
        let result = plan
            .run(
                "true",
                false,
                &mut EffectBindings::new(&mut optimized, &grants, &grants, &grants),
            )
            .unwrap();
        let mut reference = world();
        assert_eq!(
            plan.reference(
                "true",
                false,
                &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
            )
            .unwrap(),
            result
        );
        assert!(
            result
                .0
                .starts_with("⟨early: false, due: true, elapsed: 1000000000, wall: "),
            "{}",
            result.0
        );
        if to == i64::MAX {
            assert_eq!(
                optimized.clock.wall_now().unwrap_err().class,
                FailureClass::Arithmetic
            );
        }
    }
}

#[test]
fn grants_intersect_and_missing_support_is_checked_before_an_untaken_branch() {
    let (_dir, entry) = fixture(DEADLINE);
    let linked = Project::load(entry.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let all = all_grants();
    let no_wall = EffectGrants::default().monotonic_clock().timer();
    let mut missing = VirtualProvider::default();
    let failure = plan
        .run(
            "false",
            false,
            &mut EffectBindings::new(&mut missing, &all, &all, &all),
        )
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::MissingProvider);
    for (operator, package, delegated) in [
        (&no_wall, &all, &all),
        (&all, &no_wall, &all),
        (&all, &all, &no_wall),
    ] {
        let mut provider = VirtualProvider::default().with_clock(clock(0));
        let mut binding = EffectBindings::new(&mut provider, operator, package, delegated);
        assert!(plan.run("false", false, &mut binding).is_ok());
        let failure = plan.run("true", false, &mut binding).unwrap_err();
        assert_eq!(failure.class, FailureClass::HostOperation);
        assert_eq!(failure.operation.as_deref(), Some("wallNow"));
    }
    let mut provider = VirtualProvider::default().with_clock(clock(0));
    let no_timer = EffectGrants::default().monotonic_clock().wall_clock();
    let failure = plan
        .run(
            "true",
            false,
            &mut EffectBindings::new(&mut provider, &all, &all, &no_timer),
        )
        .unwrap_err();
    assert_eq!(failure.operation.as_deref(), Some("sleepUntil"));
    assert_eq!(failure.class, FailureClass::HostOperation);
    assert_eq!(provider.wall_now().unwrap().unix_nanos(), 0);
}

#[test]
fn time_intrinsics_use_unified_application_and_flowing_last() {
    let (_dir, entry) = fixture(
        r#"use std.time as t
main() → ⟨direct: String ∥ piped: String ∥ captured: String ∥ duration: Duration⟩ ←
  stamp ← t.fromUnixNanoseconds(-1)
  formatUtc ← t.formatTimestamp(stamp, "UTC")
  ⟨direct: t.formatTimestamp(stamp, "UTC", "fixed-offset-v1") ∥ piped: "fixed-offset-v1" → t.formatTimestamp(stamp, "UTC") ∥ captured: "fixed-offset-v1" → formatUtc ∥ duration: t.seconds(1)⟩
"#,
    );
    let date = "\"1969-12-31T23:59:59.999999999Z\"";
    assert_eq!(
        successful(cli(&entry, "run", &[])).trim(),
        format!(
            "⟨direct: {date}, piped: {date}, captured: {date}, duration: Duration(1000000000ns)⟩"
        )
    );
    for (body, message) in [
        ("t.monotonicNow", "is a function; write"),
        ("1 → t.monotonicNow", "extra argument 1"),
    ] {
        fs::write(
            &entry,
            format!("use std.time as t\nmain() → Instant ← {body}\n"),
        )
        .unwrap();
        let output = cli(&entry, "plan", &[]);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
    }
}

#[test]
fn ordered_time_keeps_nominal_types_and_rejects_opaque_values_in_sorted_json() {
    let (_dir, entry) = fixture(
        "use std.time as clock\n\
         type Stamp ← Stamp(Timestamp)\n\
         main() → Stamp ← Stamp(clock.wallNow())\n",
    );
    assert!(
        successful(cli(&entry, "run", &["--clock-wall"])).starts_with("⟨result: Stamp(Timestamp(")
    );
    for value in [
        "Stamp(clock.wallNow())",
        "clock.monotonicNow()",
        "Some(clock.monotonicNow())",
        "Ok(Some(Stamp(clock.wallNow())))",
        "Err(Some(clock.monotonicNow()))",
    ] {
        fs::write(
            &entry,
            format!(
                "use std.time as clock\n\
                 type Stamp ← Stamp(Timestamp)\n\
                 main() → String ← serializeSorted(mapFromEntries([(1, {value})]))\n"
            ),
        )
        .unwrap();
        let result = cli(&entry, "plan", &["--explain"]);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("serializeSorted"),
            "{result:?}"
        );
    }
}

#[test]
fn independent_domains_cannot_be_subtracted_compared_or_used_as_timer_deadlines() {
    let own = ClockDomain::default();
    let foreign = ClockDomain::default();
    assert_eq!(
        own.instant(10).since(&own.instant(20)).unwrap().as_nanos(),
        -10
    );
    assert_eq!(
        own.instant(i64::MAX)
            .since(&own.instant(i64::MIN))
            .unwrap_err()
            .class,
        FailureClass::Arithmetic
    );
    assert_eq!(
        own.instant(i64::MAX)
            .checked_add(Duration::from_nanos(1))
            .unwrap_err()
            .class,
        FailureClass::Arithmetic
    );
    for failure in [
        own.instant(3).since(&foreign.instant(2)).unwrap_err(),
        own.instant(3).reached(&foreign.instant(2)).unwrap_err(),
        clock(0).sleep_until(&foreign.instant(2)).unwrap_err(),
    ] {
        assert_eq!(failure.class, FailureClass::Precondition);
        assert!(failure.message.contains("different clock domain"));
    }

    // A provider can return an instant from another model/domain. The
    // interpreter keeps its identity, so the language check still rejects it.
    struct SwitchingClock([Instant; 2], usize);
    impl EffectProvider for SwitchingClock {
        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::MonotonicClock
        }

        fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
            let now = self.0[self.1].clone();
            self.1 += 1;
            Ok(now)
        }
    }
    let (_dir, entry) = fixture(
        "use std.time (monotonicNow, since)\nmain() → Duration ← since(monotonicNow(), monotonicNow())\n",
    );
    let linked = Project::load(entry.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().monotonic_clock();
    let mut provider = SwitchingClock([own.instant(3), foreign.instant(2)], 0);
    let failure = plan
        .run(
            "",
            false,
            &mut EffectBindings::new(&mut provider, &grants, &grants, &grants),
        )
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::Precondition);
    assert_eq!(failure.operation.as_deref(), Some("since"));
}

#[test]
fn virtual_relative_sleep_advances_both_clocks_and_past_deadlines_return_immediately() {
    let mut clock = clock(-3);
    let start = clock.monotonic_now();
    clock.sleep(Duration::from_nanos(5)).unwrap();
    clock.sleep_until(&start).unwrap();
    clock.sleep(Duration::from_nanos(0)).unwrap();
    assert_eq!(clock.monotonic_now().since(&start).unwrap().as_nanos(), 5);
    assert_eq!(clock.wall_now().unwrap().unix_nanos(), 2);
    let negative = clock.sleep(Duration::from_nanos(-1)).unwrap_err();
    assert_eq!(negative.class, FailureClass::Precondition);
    let overflow = clock.sleep(Duration::from_nanos(i64::MAX)).unwrap_err();
    assert_eq!(overflow.class, FailureClass::Arithmetic);
    assert_eq!(clock.monotonic_now().since(&start).unwrap().as_nanos(), 5);
    assert_eq!(clock.wall_now().unwrap().unix_nanos(), 2);
}

#[test]
fn signed_units_and_date_rules_are_checked_in_the_standard_module() {
    let (_dir, entry) = fixture(
        "use std.time as t\nmain() → ⟨same: Bool ∥ nanos: Int ∥ date: String⟩ ← \
        ⟨same: t.seconds(1) = t.milliseconds(1000) ∥ nanos: t.asNanoseconds(t.subtractDuration(t.nanoseconds(-7), t.nanoseconds(-2))) ∥ \
        date: t.formatTimestamp(t.fromUnixNanoseconds(-1), \"+01:00\", \"fixed-offset-v1\")⟩\n",
    );
    assert_eq!(
        successful(cli(&entry, "run", &[])).trim(),
        "⟨same: true, nanos: -5, date: \"1970-01-01T00:59:59.999999999+01:00\"⟩"
    );
    for (body, result, operation, class) in [
        ("t.seconds(9223372037)", "Duration", "seconds", "arithmetic"),
        (
            "t.milliseconds(-9223372036855)",
            "Duration",
            "milliseconds",
            "arithmetic",
        ),
        (
            "t.addDuration(t.nanoseconds(9223372036854775807), t.nanoseconds(1))",
            "Duration",
            "addDuration",
            "arithmetic",
        ),
        (
            "t.formatTimestamp(t.fromUnixNanoseconds(0), \"\", \"fixed-offset-v1\")",
            "String",
            "formatTimestamp",
            "precondition",
        ),
        (
            "t.formatTimestamp(t.fromUnixNanoseconds(0), \"UTC\", \"latest\")",
            "String",
            "formatTimestamp",
            "precondition",
        ),
    ] {
        fs::write(
            &entry,
            format!("use std.time as t\nmain() → {result} ← {body}\n"),
        )
        .unwrap();
        let failure = failed(cli(&entry, "run", &["--json"]));
        assert_eq!(failure["class"], class, "{failure}");
        assert_eq!(failure["operation"], operation, "{failure}");
    }
    assert_eq!(
        Timestamp::from_unix_nanos(951_782_400_000_000_000)
            .format("UTC", "fixed-offset-v1")
            .unwrap(),
        "2000-02-29T00:00:00.000000000Z"
    );
    assert_eq!(
        Timestamp::from_unix_nanos(i64::MIN)
            .format("UTC", "fixed-offset-v1")
            .unwrap(),
        "1677-09-21T00:12:43.145224192Z"
    );
    assert_eq!(
        Timestamp::from_unix_nanos(i64::MAX)
            .format("UTC", "fixed-offset-v1")
            .unwrap(),
        "2262-04-11T23:47:16.854775807Z"
    );
}

#[test]
fn cli_can_grant_each_clock_independently_and_manifest_denial_wins() {
    let (_dir, entry) = fixture(
        "use std.time as t\nmain() → Bool ←\n  start ← t.monotonicNow()\n  _ ← t.sleepUntil(start)\n  t.reached(t.monotonicNow(), start)\n",
    );
    let missing = failed(cli(&entry, "run", &["--json"]));
    assert_eq!(missing["class"], "missing_provider");
    assert_eq!(missing["operation"], "time.monotonic");
    let denied = failed(cli(&entry, "run", &["--clock-monotonic", "--json"]));
    assert_eq!(denied["class"], "host_operation");
    assert_eq!(denied["operation"], "sleepUntil");
    assert_eq!(
        successful(cli(&entry, "run", &["--timer", "--clock-monotonic"])).trim(),
        "⟨result: true⟩"
    );
    fs::write(
        &entry,
        "use std.time as t\nmain() → Unit ← t.sleep(t.nanoseconds(-1))\n",
    )
    .unwrap();
    let negative = failed(cli(&entry, "run", &["--timer", "--json"]));
    assert_eq!(negative["class"], "precondition");
    assert_eq!(negative["operation"], "sleep");
    assert_eq!(negative["message"], "sleep duration is negative");

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(
        src.join("main.tes"),
        "use std.time as t\nmain() → Timestamp ← t.wallNow()\n",
    )
    .unwrap();
    let manifest = dir.path().join("tessera.toml");
    let package = "[package]\nname = 'clock_app'\nversion = '0.1.0'\n[grants]\nmonotonic_clock = true\ntimer = true\n";
    fs::write(&manifest, package).unwrap();
    let denied = failed(cli(&manifest, "run", &["--clock-wall", "--json"]));
    assert_eq!(denied["class"], "host_operation");
    assert_eq!(denied["operation"], "wallNow");
    fs::write(&manifest, format!("{package}wall_clock = true\n")).unwrap();
    assert!(
        successful(cli(&manifest, "run", &["--clock-wall"])).starts_with("⟨result: Timestamp(")
    );
}

#[test]
fn cli_reports_time_signatures_effects_and_native_target() {
    let (_dir, entry) = fixture(DEADLINE);
    let plan: serde_json::Value =
        serde_json::from_str(&successful(cli(&entry, "plan", &["--primitives"]))).unwrap();
    let slots = plan["slots"].as_array().unwrap();
    for (name, signature, effects, simulation) in [
        (
            "monotonicNow",
            "() → Instant",
            vec!["time.monotonic"],
            "virtual clock",
        ),
        (
            "wallNow",
            "() → Timestamp",
            vec!["time.wall"],
            "virtual clock",
        ),
        (
            "sleepUntil",
            "Instant → Unit",
            vec!["time.timer"],
            "virtual clock",
        ),
        ("since", "Instant × Instant → Duration", vec![], "pure"),
    ] {
        let primitive = slots
            .iter()
            .map(|slot| &slot["primitive"])
            .find(|primitive| primitive["name"] == name)
            .unwrap();
        assert_eq!(primitive["signature"], signature);
        assert_eq!(primitive["effects"], serde_json::json!(effects));
        assert_eq!(
            primitive["targets"],
            serde_json::json!(["cpu", "interpreter"])
        );
        assert_eq!(primitive["simulation"], simulation);
    }
    let effects: serde_json::Value =
        serde_json::from_str(&successful(cli(&entry, "effects", &["--json"]))).unwrap();
    let summary = &effects
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "main")
        .unwrap()["effects"];
    assert_eq!(
        summary["inferred"],
        serde_json::json!(["time.monotonic", "time.timer", "time.wall"])
    );
    assert!(
        summary["checked_failures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|failure| failure == "precondition")
    );
    for backend in builds::backends() {
        let build = cli(
            &entry,
            "build",
            &[
                "--backend",
                backend,
                "-o",
                entry.with_extension(backend).to_str().unwrap(),
                "--json",
            ],
        );
        if cfg!(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_env = "gnu"
        )) {
            successful(build);
            let app = entry.with_extension(backend);
            let denial = failed(Command::new(&app).arg("--json").output().unwrap());
            assert_eq!(denial["class"], "missing_provider");
            let mut child = Command::new(app)
                .args(["--clock-monotonic", "--clock-wall", "--timer"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"false").unwrap();
            let output = successful(child.wait_with_output().unwrap());
            assert!(output.contains("due: true"), "{output}");
            assert!(output.contains("1970-01-01"), "{output}");
        } else {
            assert_eq!(failed(build)["class"], "unsupported_target");
        }
    }
}
