use serde_json::{Value, json};
use std::{
    io::{ErrorKind, Write},
    process::{Command, Output, Stdio},
};
use tessera::{
    ExecutionFailure, ExecutionLimits, FailureClass,
    modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project},
    simulation::scheduler::SpawnPath,
};

const ALIASES: &str = "examples/execution-limits.tes";
const TASKS: &str = "tests/fixtures/machine/budget-tasks.tes";
const WAIT: &str = "tests/fixtures/machine/budget-wait.tes";
const RESUMED: &str = "tests/fixtures/machine/budget-resumed.tes";
const GROUPS: &str = "tests/fixtures/tasks/concurrent-pair.tes";
const LOOPS: &str = "examples/loop-progress.tes";
const STALLED: &str = "tests/fixtures/machine/zero-progress.tes";
const INPUT: &str = "[[7,8,9]]";

fn run(path: &str, input: &str, flags: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["run", path, "--json"])
        .args(flags)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        // Static rejection can close stdin before launcher admission.
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn failure(output: Output, class: &str) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(report["class"], class, "{report:#}");
    report
}

fn exhausted(output: Output, unit: &str, permitted: usize, observed: usize) -> Value {
    let report = failure(output, "resource_limit");
    assert_eq!(
        report["counts"],
        json!({"unit": unit, "permitted": permitted, "observed": observed})
    );
    assert!(report["declaration"]["line"].is_number(), "{report:#}");
    report
}

#[test]
fn shared_prefixes_charge_the_input_backing_once_and_fail_at_exact_limits() {
    // 8 frame units, 2 launcher argument units, 4 input sequence units,
    // 4 output sequence units. The three output slots alias the input.
    assert_eq!(
        success(run(
            ALIASES,
            INPUT,
            &["--max-work=19", "--max-memory=18", "--require-termination"],
        )),
        "⟨result: [[7, 8, 9], [7, 8, 9], [7, 8, 9]]⟩"
    );
    exhausted(
        run(ALIASES, INPUT, &["--max-work=18"]),
        "work_steps",
        18,
        19,
    );
    exhausted(run(ALIASES, INPUT, &["--max-work=0"]), "work_steps", 0, 1);
    let report = exhausted(
        run(ALIASES, INPUT, &["--max-memory=17"]),
        "memory_units",
        17,
        18,
    );
    assert_eq!(report["operation"], "scan");
    assert_eq!(report["declaration"]["line"], 4);
    assert_eq!(
        exhausted(
            run(ALIASES, INPUT, &["--max-memory=17", "--strict-opt"]),
            "memory_units",
            17,
            18,
        ),
        report,
    );
}

#[test]
fn queued_children_share_the_meter_and_cancellation_does_not_refund_memory() {
    // The first child would index out of bounds if it ran. The second
    // still has to reserve capture/frame capacity and charge its work.
    assert_eq!(
        success(run(TASKS, INPUT, &["--max-work=25", "--max-memory=119"])),
        "⟨result: Some([8, 9, 10])⟩"
    );
    exhausted(run(TASKS, INPUT, &["--max-work=24"]), "work_steps", 24, 25);
    let child = exhausted(run(TASKS, INPUT, &["--max-work=20"]), "work_steps", 20, 21);
    assert!(child["message"].as_str().unwrap().contains("task root/1"));
    let spawn = exhausted(
        run(TASKS, INPUT, &["--max-memory=112"]),
        "memory_units",
        112,
        113,
    );
    assert_eq!(spawn["operation"], "spawn");
    let map = exhausted(
        run(TASKS, INPUT, &["--max-memory=118"]),
        "memory_units",
        118,
        119,
    );
    assert_eq!(map["operation"], "map");
    assert!(map["message"].as_str().unwrap().contains("task root/1"));
}

#[test]
fn static_admission_is_independent_of_meter_exhaustion_and_runtime_progress() {
    let retries = ["--only", "retries", "--require-termination"];
    assert_eq!(success(run(LOOPS, "3", &retries)), "⟨result: 0⟩");
    exhausted(
        run(
            LOOPS,
            "3",
            &[retries[0], retries[1], retries[2], "--max-work=0"],
        ),
        "work_steps",
        0,
        1,
    );
    for path in [STALLED, TASKS, LOOPS] {
        let report = failure(
            run(path, "invalid launcher input", &["--require-termination"]),
            "precondition",
        );
        assert_eq!(report["operation"], "termination", "{report:#}");
        assert!(report["declaration"]["line"].is_number());
    }
    let stalled = failure(run(STALLED, "2", &["--max-work=100"]), "precondition");
    assert!(
        stalled["message"]
            .as_str()
            .unwrap()
            .contains("must decrease")
    );
    assert_eq!(
        success(run(LOOPS, "2 2 0", &["--max-work=100", "--max-memory=100"])),
        "⟨parse: Err(Advance(2))⟩"
    );
}

#[test]
fn refuses_provider_waits_even_with_timer_authority() {
    let report = failure(
        run(WAIT, "", &["--timer", "--max-work=100"]),
        "unsupported_target",
    );
    assert_eq!(report["target"], "scalar execution contracts");
    assert_eq!(report["declaration"]["line"], 4);
}

#[derive(Default)]
struct FirstTask {
    chosen: Vec<SpawnPath>,
}

impl EffectProvider for FirstTask {
    fn supports(&self, _: Capability) -> bool {
        false
    }

    fn schedules_tasks(&self) -> bool {
        true
    }

    fn choose_task(&mut self, runnable: Vec<SpawnPath>) -> Result<usize, ExecutionFailure> {
        self.chosen.push(runnable[0].clone());
        Ok(0)
    }
}

#[test]
fn resumption_keeps_iteration_charges_and_cancels_a_parked_child() {
    let linked = Project::load(RESUMED).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default();
    let execute = |limits| {
        let mut provider = FirstTask::default();
        let result = plan
            .run_entry_limited(
                "[[7,8,9],[0,1,1,3,3]]",
                false,
                &mut EffectBindings::new(&mut provider, &grants, &grants, &grants),
                limits,
            )
            .map(|(value, _)| value);
        (result, provider.chosen)
    };
    let work = 128;
    let memory = 923;
    let (result, chosen) = execute(ExecutionLimits {
        work: Some(work),
        memory: Some(memory),
        require_termination: false,
    });
    assert_eq!(
        result.unwrap(),
        "⟨result: (Some([8, 9, 10]), Some([[7, 8, 9], [7, 8, 9], [7, 8, 9]]), Some([7, 0, 17, 0]))⟩"
    );
    let child = |ordinal| {
        chosen
            .iter()
            .filter(|path| path.ordinals() == [ordinal])
            .count()
    };
    assert_eq!(child(0), 1, "parked child must never be resumed");
    for ordinal in [1, 2, 3] {
        assert!(child(ordinal) > 1, "child {ordinal} must resume");
    }
    for (limits, unit, expected) in [
        (
            ExecutionLimits {
                work: Some(work - 1),
                ..Default::default()
            },
            "work_steps",
            work,
        ),
        (
            ExecutionLimits {
                memory: Some(memory - 1),
                ..Default::default()
            },
            "memory_units",
            memory,
        ),
    ] {
        let error = execute(limits).0.unwrap_err();
        assert_eq!(error.class, FailureClass::ResourceLimit, "{error}");
        let counts = error.counts.unwrap();
        assert_eq!(
            (counts.unit, counts.permitted, counts.observed),
            (unit, expected - 1, expected)
        );
    }
}

#[test]
fn rejects_unmetered_parser_and_array_paths_before_input_admission() {
    let parser = failure(
        run(
            "tests/fixtures/backends/parse-stream.tes",
            "invalid launcher input",
            &["--max-work=100"],
        ),
        "unsupported_target",
    );
    assert_eq!(parser["target"], "scalar execution contracts");
    let dims = failure(
        run(
            "examples/matmul.tes",
            "",
            &["--max-work=100", "--dims", "m=2,k=3,n=2"],
        ),
        "unsupported_target",
    );
    assert_eq!(dims["target"], "array");
}

#[test]
fn task_groups_reject_each_execution_contract_before_input_admission() {
    assert_eq!(
        success(run(GROUPS, "[[1,2,3]]", &[])),
        "⟨result: (\"doubled\", [2, 4, 6])⟩"
    );
    for flag in ["--max-work=100", "--max-memory=100"] {
        let report = failure(
            run(GROUPS, "invalid launcher input", &[flag]),
            "unsupported_target",
        );
        assert_eq!(report["target"], "scalar execution contracts");
        assert_eq!(report["operation"], "mapConcurrent");
        assert_eq!(report["call"]["line"], 6);
    }
    let report = failure(
        run(GROUPS, "invalid launcher input", &["--require-termination"]),
        "precondition",
    );
    assert_eq!(report["operation"], "termination");
    assert_eq!(report["call"]["line"], 6);
}

#[test]
fn limits_select_unfused_segment_dispatch_including_empty_segments() {
    let fixture = "tests/fixtures/segmented-offsets.tes";
    let input = "[[0,2,2,3],[4,5,6]]";
    let explained = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["plan", fixture, "--explain"])
        .output()
        .unwrap();
    assert!(success(explained).contains("fused checked Int add"));
    let first_exhaustion = exhausted(
        run(fixture, input, &["--max-work=41"]),
        "work_steps",
        41,
        42,
    );
    assert_eq!(
        exhausted(
            run(fixture, input, &["--max-work=41", "--strict-opt"]),
            "work_steps",
            41,
            42,
        ),
        first_exhaustion,
    );
    for flags in [&["--max-work=42"][..], &["--max-work=42", "--strict-opt"]] {
        assert_eq!(
            success(run(fixture, input, flags)),
            "⟨checked: Ok([9, 0, 6])⟩",
        );
    }
}
