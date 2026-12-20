use super::{print_status, publish_with, read};
use serde_json::json;
use std::{io::Write, path::Path, process::ExitCode};
use tessera::replay::{MAX_BYTES, Recording, RegressionRefusal, propose, reviewed_source};

pub const PROPOSE_USAGE: &str =
    "tessera replay propose RECORDING AFFECTED.tes REPAIRED.tes --oracle APPROVAL.json [--json]";
pub const APPLY_USAGE: &str = "tessera replay apply RECORDING AFFECTED.tes REPAIRED.tes NEW.tes --oracle APPROVAL.json --review ID [--json]";

fn source(path: &str) -> Result<String, String> {
    let bytes = read(path)?;
    if bytes.len() > MAX_BYTES {
        return Err("synthetic source exceeds the byte limit".into());
    }
    String::from_utf8(bytes).map_err(|_| "synthetic source is not UTF-8".into())
}

fn refuse(reason: RegressionRefusal, json: bool) -> ExitCode {
    print_status(reason, json);
    ExitCode::FAILURE
}

pub(super) fn run(args: &[&str], json: bool) -> Result<ExitCode, String> {
    let (incident, affected, repaired, oracle, apply) = match args {
        ["propose", incident, affected, repaired, "--oracle", oracle] => {
            (*incident, *affected, *repaired, *oracle, None)
        }
        [
            "apply",
            incident,
            affected,
            repaired,
            destination,
            "--oracle",
            oracle,
            "--review",
            review,
        ] => (
            *incident,
            *affected,
            *repaired,
            *oracle,
            Some((*destination, *review)),
        ),
        ["propose", _, _, _] => return Ok(refuse(RegressionRefusal::MissingOracle, json)),
        _ => return Err(format!("usage: {PROPOSE_USAGE}\n       {APPLY_USAGE}")),
    };
    let Ok(approval) = read(oracle) else {
        return Ok(refuse(RegressionRefusal::MissingOracle, json));
    };
    if approval.len() > MAX_BYTES {
        return Ok(refuse(RegressionRefusal::MissingOracle, json));
    }
    let Ok(recording) = Recording::decode(&read(incident)?) else {
        return Ok(refuse(RegressionRefusal::InsufficientRecording, json));
    };
    let affected = source(affected)?;
    let repaired = source(repaired)?;
    let approval = Some(approval.as_slice());
    if let Some((destination, review)) = apply {
        let source = match reviewed_source(&recording, approval, &affected, &repaired, review) {
            Ok(source) => source,
            Err(reason) => return Ok(refuse(reason, json)),
        };
        if Path::new(destination)
            .extension()
            .is_none_or(|ext| ext != "tes")
        {
            return Err("reviewed source requires a new .tes destination".into());
        }
        publish_with(Path::new(destination), |file| {
            file.write_all(source.as_bytes())
        })
        .map_err(|error| format!("cannot publish reviewed source: {error}"))?;
        if json {
            println!("{}", json!({"schema": 1, "status": "applied"}));
        } else {
            println!("published reviewed simulation source");
        }
    } else {
        let proposal = match propose(&recording, approval, &affected, &repaired) {
            Ok(proposal) => proposal,
            Err(reason) => return Ok(refuse(reason, json)),
        };
        if json {
            println!(
                "{}",
                serde_json::to_string(&proposal).map_err(|error| error.to_string())?
            );
        } else {
            println!(
                "Oracle: {}\nAffected snapshot: {}\nRepaired snapshot: {}\nReview ID: {}\n{}",
                proposal.oracle,
                proposal.affected_snapshot,
                proposal.repaired_snapshot,
                proposal.review_id,
                proposal.diff,
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}
