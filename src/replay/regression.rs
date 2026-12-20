//! Incident-to-test proposals for the modeled preservation obligation.
use super::{Eligibility, Identity, Mode, Recording, reexecute, state_key};
use crate::{
    FailureClass,
    modules::{EDITION, IoError, standalone_source_id},
    simulation::{Operation, OperationOutcome, TaskId, Transition, native},
};
use serde::{Deserialize, Serialize};

const OBLIGATION: &str = "preserve_previous_after_disk_full";
const FAILURE_CASE: &str = "failed update preserves the saved config";
const SUCCESS_CASE: &str = "successful update replaces the saved config";
const PATH: &str = "config.txt";

const CHECKS: &str = r#"
sim "failed update preserves the saved config"
  setup
    sim.model("files/1")
    sim.model("process/1")
    sim.writeFile("config.txt", "version=1")
    sim.writeFile("empty.tmp", "")
    sim.grantWrite("config.txt")
    sim.grantWrite("empty.tmp")
  fault
    next writeText("config.txt") fails DiskFull
  run
    saved ← main("config.txt", "version=2")
    sim.acknowledge("saved")
    sim.restart()
  expect
    saved = Err(DiskFull)
    sim.acknowledged("saved") = "DiskFull"
    sim.file("config.txt") = "version=1"

sim "successful update replaces the saved config"
  setup
    sim.model("files/1")
    sim.model("process/1")
    sim.writeFile("config.txt", "version=1")
    sim.writeFile("empty.tmp", "")
    sim.grantWrite("config.txt")
    sim.grantWrite("empty.tmp")
  run
    saved ← main("config.txt", "version=2")
    sim.acknowledge("saved")
    sim.restart()
  expect
    saved is Ok
    sim.acknowledged("saved") = "Ok"
    sim.file("config.txt") = "version=2"
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RegressionRefusal {
    MissingOracle,
    InsufficientRecording,
    PrivateFixture,
    BeforeDoesNotReproduce,
    RepairDoesNotPreserve,
    ReplacementDoesNotSucceed,
    SnapshotMismatch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval<'a> {
    schema: u32,
    classification: &'a str,
    oracle: &'a str,
}

#[derive(Debug, Serialize)]
pub struct Proposal {
    pub schema: u32,
    pub oracle: &'static str,
    pub affected_snapshot: String,
    pub repaired_snapshot: String,
    pub review_id: String,
    pub diff: String,
}

/// Propose an independently verified native simulation diff. Approval
/// attests that both supplied source snapshots may become public fixtures.
/// Recording inputs are used only for strict confirmation, never for
/// fixture text or diagnostics.
pub fn propose(
    recording: &Recording,
    approval: Option<&[u8]>,
    affected: &str,
    repaired: &str,
) -> Result<Proposal, RegressionRefusal> {
    use RegressionRefusal::{
        BeforeDoesNotReproduce, InsufficientRecording, MissingOracle, PrivateFixture,
        RepairDoesNotPreserve, ReplacementDoesNotSucceed,
    };
    let approval: Approval<'_> = approval
        .and_then(|bytes| serde_json::from_slice(bytes).ok())
        .ok_or(MissingOracle)?;
    if approval.schema != 1 || approval.oracle != OBLIGATION {
        return Err(MissingOracle);
    }
    if approval.classification != "synthetic" {
        return Err(PrivateFixture);
    }

    let original = reexecute(recording, None, Mode::Strict);
    if original.eligibility != Eligibility::Complete
        || original.first_divergence.is_some()
        || original.failure != Some(OBLIGATION)
    {
        return Err(InsufficientRecording);
    }
    if !affected.ends_with('\n') {
        return Err(BeforeDoesNotReproduce);
    }
    if !repaired.ends_with('\n') {
        return Err(RepairDoesNotPreserve);
    }
    let before = synthetic_trial(affected, FAILURE_CASE, BeforeDoesNotReproduce)?;
    if !matches!(&before.outcome, native::Verdict::Failed { failure }
        if failure.class == FailureClass::Postcondition)
        || !disk_full_after_write(&before)
        || !matches!(
            before.transitions.as_slice(),
            [.., restart, outcome, acknowledgment, preservation]
                if restart.operation == Operation::Restart
                    && ok_check(outcome)
                    && ok_check(acknowledgment)
                    && preservation.operation == Operation::Check
                    && preservation.outcome == OperationOutcome::Aborted(FailureClass::Postcondition)
        )
    {
        return Err(BeforeDoesNotReproduce);
    }
    let after = synthetic_trial(repaired, FAILURE_CASE, RepairDoesNotPreserve)?;
    if !matches!(after.outcome, native::Verdict::Passed) || !disk_full_after_write(&after) {
        return Err(RepairDoesNotPreserve);
    }
    let success = synthetic_trial(repaired, SUCCESS_CASE, ReplacementDoesNotSucceed)?;
    if !matches!(success.outcome, native::Verdict::Passed) {
        return Err(ReplacementDoesNotSucceed);
    }
    let affected_snapshot = source_id(affected);
    let repaired_snapshot = source_id(repaired);
    let diff = insertion_diff(repaired);
    let review_id = state_key(&(
        "incident-regression/1",
        &Identity::current(),
        &affected_snapshot,
        &repaired_snapshot,
        &diff,
    ));
    Ok(Proposal {
        schema: 1,
        oracle: OBLIGATION,
        affected_snapshot,
        repaired_snapshot,
        review_id,
        diff,
    })
}

/// Re-verify the recording, approved oracle, both snapshots, and the exact
/// proposed bytes before handing source to the caller for publication.
pub fn reviewed_source(
    recording: &Recording,
    approval: Option<&[u8]>,
    affected: &str,
    repaired: &str,
    reviewed_id: &str,
) -> Result<String, RegressionRefusal> {
    if propose(recording, approval, affected, repaired)?.review_id != reviewed_id {
        return Err(RegressionRefusal::SnapshotMismatch);
    }
    Ok([repaired, CHECKS].concat())
}

fn source_id(source: &str) -> String {
    standalone_source_id(EDITION, source).to_hex().to_string()
}

fn insertion_diff(source: &str) -> String {
    let line = source.lines().count();
    let inserted = CHECKS.lines().count();
    let mut diff = format!(
        "--- repaired.tes\n+++ repaired.tes\n@@ -{line},0 +{},{inserted} @@\n",
        line + 1
    );
    for line in CHECKS.lines() {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

fn synthetic_trial(
    source: &str,
    case: &str,
    refusal: RegressionRefusal,
) -> Result<native::Trial, RegressionRefusal> {
    native::run_restricted(&[source, CHECKS].concat(), case).map_err(|error| match error {
        native::RestrictedCaseError::Invalid => refusal,
        native::RestrictedCaseError::SecretDependent => RegressionRefusal::PrivateFixture,
    })
}

fn ok_check(transition: &Transition) -> bool {
    transition.operation == Operation::Check && transition.outcome == OperationOutcome::Ok
}

fn disk_full_after_write(trial: &native::Trial) -> bool {
    trial
        .transitions
        .iter()
        .take_while(|transition| transition.operation != Operation::Restart)
        .any(|transition| {
            transition.task == TaskId::ROOT
                && matches!(&transition.operation, Operation::WriteText(path) if path == PATH)
                && transition.outcome == OperationOutcome::IoError(IoError::DiskFull)
                && transition.fault.is_some()
        })
}
