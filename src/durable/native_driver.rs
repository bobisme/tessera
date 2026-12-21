// Standalone driver for generated durable frames. The journal owns writer
// exclusion and atomic commits; frames do no I/O. A timer completion and the
// continuation's next head commit together, so only uncommitted work can rerun.
use crate::{FrameStep, NativeFailure, PROGRAM_IDENTITY, SCHEMA_IDENTITY, journal};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    path::PathBuf,
    process::ExitCode,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const IDENTITY: journal::Identity<'static> = journal::Identity {
    program: PROGRAM_IDENTITY,
    state_codec: SCHEMA_IDENTITY,
};
const START_EVENT: &str = "start/1";
const HEAD_FORMAT: &[u8] = b"TESDRIVER_HEAD\x01";
const INTENT_FORMAT: &[u8] = b"TESDRIVER_INTENT\x01";
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    warnings: Vec<String>,
    state: State,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum State {
    Parked {
        frame: Vec<u8>,
        operation_id: String,
    },
    Complete {
        output: String,
    },
    Failed {
        text: String,
        json: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Intent {
    Timer { due_unix_ns: u64 },
}

struct Pending {
    due_unix_ns: u64,
    // The completion event records the exact intent that fired.
    payload: Vec<u8>,
}

struct Workflow {
    revision: i64,
    head: Head,
    pending: Option<Pending>,
}

fn corrupt(workflow: &str, reason: impl std::fmt::Display) -> Box<dyn std::error::Error> {
    format!("corrupt durable workflow {workflow:?}: {reason}").into()
}

// Bind the versioned payload to its journal position. The checksum detects
// accidental damage (including misplaced records), not hostile modifications.
fn digest(
    format: &[u8],
    workflow: &str,
    revision: i64,
    operation: &str,
    body: &[u8],
) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(format);
    hash.update(workflow.as_bytes());
    hash.update(b"\0");
    hash.update(&revision.to_le_bytes());
    hash.update(operation.as_bytes());
    hash.update(b"\0");
    hash.update(body);
    hash.finalize()
}

fn encode(
    format: &[u8],
    workflow: &str,
    revision: i64,
    operation: &str,
    value: &impl Serialize,
) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(value)?;
    let hash = digest(format, workflow, revision, operation, &body);
    let mut bytes = Vec::with_capacity(format.len() + hash.as_bytes().len() + body.len());
    bytes.extend_from_slice(format);
    bytes.extend_from_slice(hash.as_bytes());
    bytes.extend(body);
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(
    format: &[u8],
    workflow: &str,
    revision: i64,
    operation: &str,
    bytes: &[u8],
) -> Result<T> {
    let (hash, body) = bytes
        .strip_prefix(format)
        .and_then(|bytes| bytes.split_first_chunk::<32>())
        .ok_or_else(|| corrupt(workflow, "incompatible driver record format"))?;
    if digest(format, workflow, revision, operation, body).as_bytes() != hash {
        return Err(corrupt(workflow, "driver record checksum mismatch"));
    }
    serde_json::from_slice(body).map_err(|error| corrupt(workflow, error))
}

fn completion_id(operation_id: &str) -> String {
    format!("timer/1/{operation_id}")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0')
}

fn check_frame(workflow: &str, operation_id: &str, frame: &[u8]) -> Result<()> {
    let suspension = crate::validate_state(frame).map_err(|error| corrupt(workflow, error))?;
    if !valid_id(operation_id) || suspension != operation_id {
        return Err(corrupt(
            workflow,
            "frame does not match its timer operation",
        ));
    }
    Ok(())
}

fn recover(journal: &mut journal::Journal) -> Result<BTreeMap<String, Workflow>> {
    let recovered = journal.recover()?;
    let mut intents = recovered.intents.into_iter().peekable();
    let mut workflows = BTreeMap::new();
    for workflow in recovered.workflows {
        let id = workflow.workflow_id;
        if !valid_id(&id) {
            return Err(corrupt(&id, "invalid workflow ID"));
        }
        // Recovery needs the start event's identity, not the caller's input.
        // A nonempty input conflicts with this probe; the completion checks
        // below account for every revision after the start.
        match journal.consumed_revision(&id, START_EVENT, b"") {
            Ok(Some(1)) | Err(journal::Error::EventConflict) => {}
            Ok(_) => return Err(corrupt(&id, "missing or misplaced start event")),
            Err(error) => return Err(error.into()),
        }
        let head: Head = decode(HEAD_FORMAT, &id, workflow.revision, "", &workflow.state)?;
        if let State::Failed { json, .. } = &head.state {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(json)
                .map_err(|error| corrupt(&id, error))?;
        }
        let active_operation = if let State::Parked {
            frame,
            operation_id,
        } = &head.state
        {
            check_frame(&id, operation_id, frame)?;
            Some(operation_id.as_str())
        } else {
            None
        };
        let mut pending = None;
        // A timer-only frame emits exactly one intent per parked revision.
        // Every prior timer must have a matching completion in the next revision.
        let last_intent_revision = workflow.revision - i64::from(active_operation.is_none());
        for revision in 1..=last_intent_revision {
            let record = intents
                .next_if(|intent| intent.workflow_id == id && intent.revision == revision)
                .ok_or_else(|| corrupt(&id, "missing timer intent"))?;
            if record.ordinal != 0 || !valid_id(&record.operation_id) {
                return Err(corrupt(&id, "invalid timer intent ID or ordinal"));
            }
            let Intent::Timer { due_unix_ns } = decode(
                INTENT_FORMAT,
                &id,
                revision,
                &record.operation_id,
                &record.payload,
            )?;
            let consumed = journal.consumed_revision(
                &id,
                &completion_id(&record.operation_id),
                &record.payload,
            );
            if revision == workflow.revision {
                if active_operation != Some(record.operation_id.as_str()) {
                    return Err(corrupt(&id, "head does not match the active timer intent"));
                }
                match consumed {
                    Ok(None) => {}
                    Ok(Some(_)) | Err(journal::Error::EventConflict) => {
                        return Err(corrupt(&id, "active timer already has a completion"));
                    }
                    Err(error) => return Err(error.into()),
                }
                pending = Some(Pending {
                    due_unix_ns,
                    payload: record.payload,
                });
            } else {
                match consumed {
                    Ok(Some(completed)) if completed == revision + 1 => {}
                    Ok(_) | Err(journal::Error::EventConflict) => {
                        return Err(corrupt(&id, "timer completion does not match its intent"));
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        if intents
            .peek()
            .is_some_and(|intent| intent.workflow_id == id)
        {
            return Err(corrupt(&id, "unexpected timer intent"));
        }
        workflows.insert(
            id,
            Workflow {
                revision: workflow.revision,
                head,
                pending,
            },
        );
    }
    if let Some(record) = intents.next() {
        return Err(corrupt(&record.workflow_id, "timer intent has no workflow"));
    }
    Ok(workflows)
}

fn unix_ns() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_nanos()
        .try_into()?)
}

fn commit_step(
    journal: &mut journal::Journal,
    workflow_id: &str,
    expected_revision: i64,
    event_id: &str,
    event: &[u8],
    mut warnings: Vec<String>,
    step: std::result::Result<FrameStep, NativeFailure>,
) -> Result<Workflow> {
    let revision = expected_revision
        .checked_add(1)
        .ok_or("durable workflow revision overflow")?;
    let (state, pending) = match step {
        Ok(FrameStep::Park {
            state,
            delay_ns,
            operation_id,
            warnings: new_warnings,
        }) => {
            check_frame(workflow_id, operation_id, &state)?;
            warnings.extend(new_warnings);
            let due_unix_ns = unix_ns()?
                .checked_add(delay_ns)
                .ok_or("durable timer deadline overflow")?;
            let payload = encode(
                INTENT_FORMAT,
                workflow_id,
                revision,
                operation_id,
                &Intent::Timer { due_unix_ns },
            )?;
            (
                State::Parked {
                    frame: state,
                    operation_id: operation_id.into(),
                },
                Some(Pending {
                    due_unix_ns,
                    payload,
                }),
            )
        }
        Ok(FrameStep::Complete {
            output,
            warnings: new_warnings,
        }) => {
            warnings.extend(new_warnings);
            (State::Complete { output }, None)
        }
        Err(error) => (
            State::Failed {
                text: error.to_string(),
                json: error.json(),
            },
            None,
        ),
    };
    let head = Head { warnings, state };
    let bytes = encode(HEAD_FORMAT, workflow_id, revision, "", &head)?;
    let command = match (&head.state, &pending) {
        (State::Parked { operation_id, .. }, Some(pending)) => Some(journal::Command {
            operation_id,
            payload: &pending.payload,
        }),
        _ => None,
    };
    let commit = journal.commit(journal::Transition {
        workflow_id,
        expected_revision,
        event_id,
        event,
        state: &bytes,
        commands: command.as_slice(),
    })?;
    if commit != (journal::Commit::Applied { revision }) {
        return Err(corrupt(workflow_id, "unexpected commit revision"));
    }
    Ok(Workflow {
        revision,
        head,
        pending,
    })
}

fn submit(
    journal: &mut journal::Journal,
    workflows: &mut BTreeMap<String, Workflow>,
    id: &str,
    input: &[u8],
) -> Result<()> {
    match journal.consumed_revision(id, START_EVENT, input)? {
        Some(1) if workflows.contains_key(id) => return Ok(()),
        None if !workflows.contains_key(id) => {}
        _ => return Err(corrupt(id, "invalid start event revision")),
    }
    let workflow = commit_step(
        journal,
        id,
        0,
        START_EVENT,
        input,
        Vec::new(),
        crate::start(std::str::from_utf8(input)?),
    )?;
    workflows.insert(id.into(), workflow);
    Ok(())
}

fn drive(journal: &mut journal::Journal, workflows: &mut BTreeMap<String, Workflow>) -> Result<()> {
    while let Some((id, pending)) = workflows
        .iter()
        .filter_map(|(id, workflow)| workflow.pending.as_ref().map(|pending| (id, pending)))
        .min_by_key(|(_, pending)| pending.due_unix_ns)
    {
        let remaining = pending.due_unix_ns.saturating_sub(unix_ns()?);
        if remaining != 0 {
            // Recheck wall time after a bounded wait: a forward clock change
            // can make the timer due sooner; a backward change extends the wait.
            thread::sleep(Duration::from_nanos(remaining).min(Duration::from_secs(1)));
            continue;
        }
        let id = id.clone();
        let workflow = workflows.remove(&id).unwrap();
        let State::Parked {
            frame,
            operation_id,
        } = workflow.head.state
        else {
            unreachable!("only parked workflows have pending timers")
        };
        let next = commit_step(
            journal,
            &id,
            workflow.revision,
            &completion_id(&operation_id),
            &workflow.pending.unwrap().payload,
            workflow.head.warnings,
            crate::resume(&frame),
        )?;
        workflows.insert(id, next);
    }
    Ok(())
}

enum Mode {
    Create,
    Start(String),
    Restart,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<(PathBuf, Mode, bool)> {
    const USAGE: &str = "usage: --journal=PATH [--create | --start=ID] [--json]";
    const JOURNAL: &str = "--journal=";
    let (mut path, mut mode, mut json) = (None, None, false);
    for arg in args {
        if let Some(value) = arg.as_encoded_bytes().strip_prefix(JOURNAL.as_bytes()) {
            if path.is_some() || value.is_empty() {
                return Err(USAGE.into());
            }
            // SAFETY: Bytes are from this process's OsString, split immediately
            // after the ASCII '=' character at an encoded character boundary.
            path = Some(PathBuf::from(unsafe {
                OsStr::from_encoded_bytes_unchecked(value)
            }));
        } else if arg == "--json" && !json {
            json = true;
        } else if mode.is_none() {
            mode = match arg.to_str() {
                Some("--create") => Some(Mode::Create),
                Some(arg) => arg
                    .strip_prefix("--start=")
                    .filter(|id| valid_id(id))
                    .map(|id| Mode::Start(id.into())),
                None => None,
            };
            if mode.is_none() {
                return Err(USAGE.into());
            }
        } else {
            return Err(USAGE.into());
        }
    }
    Ok((path.ok_or(USAGE)?, mode.unwrap_or(Mode::Restart), json))
}

fn run(
    args: impl IntoIterator<Item = OsString>,
    mut stdin: impl Read,
    mut stdout: impl Write,
    mut stderr: impl Write,
) -> Result<bool> {
    let (path, mode, json) = parse(args)?;
    if matches!(mode, Mode::Create) {
        journal::Journal::create(path, IDENTITY)?;
        return Ok(true);
    }
    let mut journal = journal::Journal::open(path, IDENTITY)?;
    let mut workflows = recover(&mut journal)?;
    if let Mode::Start(id) = mode {
        let mut input = Vec::new();
        stdin.read_to_end(&mut input)?;
        submit(&mut journal, &mut workflows, &id, &input)?;
        workflows.retain(|workflow_id, _| *workflow_id == id);
    }
    drive(&mut journal, &mut workflows)?;
    let mut success = true;
    for workflow in workflows.into_values() {
        for warning in workflow.head.warnings {
            writeln!(stderr, "warning: {warning}")?;
        }
        match workflow.head.state {
            State::Complete { output } => writeln!(stdout, "{output}")?,
            State::Failed {
                text,
                json: diagnostic,
            } => {
                writeln!(stderr, "{}", if json { diagnostic } else { text })?;
                success = false;
            }
            State::Parked { .. } => unreachable!("drive returns only terminal heads"),
        }
    }
    stdout.flush()?;
    stderr.flush()?;
    Ok(success)
}

/// The generated executable delegates its root `main` here. Provisioning is
/// explicit. Start drives the addressed workflow; restart drives all workflows
/// without reading stdin. Terminal output and diagnostics can be replayed.
pub(crate) fn main() -> ExitCode {
    let mut stderr = io::stderr().lock();
    match run(
        std::env::args_os().skip(1),
        io::stdin(),
        io::stdout().lock(),
        &mut stderr,
    ) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            let _ = writeln!(stderr, "{error}");
            ExitCode::FAILURE
        }
    }
}
