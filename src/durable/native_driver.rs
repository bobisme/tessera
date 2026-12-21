// Standalone driver for generated durable frames. The journal owns writer
// exclusion and atomic commits; frames do no I/O. A timer completion and the
// continuation's next head commit together, so only uncommitted work can rerun.
use crate::{FrameStep, NativeFailure, PROGRAM_IDENTITY, SCHEMA_IDENTITY, frame_upgrade, journal};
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

fn check_frame<E: std::fmt::Display>(
    workflow: &str,
    operation_id: &str,
    frame: &[u8],
    validate: &impl Fn(&[u8]) -> std::result::Result<String, E>,
) -> Result<()> {
    let suspension = validate(frame).map_err(|error| corrupt(workflow, error))?;
    if !valid_id(operation_id) || suspension != operation_id {
        return Err(corrupt(
            workflow,
            "frame does not match its timer operation",
        ));
    }
    Ok(())
}

fn recover(journal: &mut journal::Journal) -> Result<BTreeMap<String, Workflow>> {
    Ok(journal.inspect(|view| recover_view(view, &crate::validate_state).map_err(validation))?)
}

fn validation(error: Box<dyn std::error::Error>) -> journal::Error {
    match error.downcast::<journal::Error>() {
        Ok(error) => *error,
        Err(error) => journal::Error::Validation(error.to_string()),
    }
}

fn recover_view<E: std::fmt::Display>(
    view: &journal::RecoveryView<'_>,
    validate: &impl Fn(&[u8]) -> std::result::Result<String, E>,
) -> Result<BTreeMap<String, Workflow>> {
    let recovered = view.recover()?;
    let mut intents = recovered.intents.into_iter().peekable();
    let mut retired = view.retired_intents()?.into_iter().peekable();
    let mut workflows = BTreeMap::new();
    for workflow in recovered.workflows {
        let id = workflow.workflow_id;
        if !valid_id(&id) {
            return Err(corrupt(&id, "invalid workflow ID"));
        }
        if !view
            .consumed_event(&id, START_EVENT)?
            .is_some_and(|event| event.revision == 1)
        {
            return Err(corrupt(&id, "missing or misplaced start event"));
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
            check_frame(&id, operation_id, frame, validate)?;
            Some(operation_id.as_str())
        } else {
            None
        };
        let mut pending = None;
        // A timer-only frame emits exactly one intent per parked revision.
        // Every prior timer must have a matching completion in the next revision.
        let last_intent_revision = workflow.revision - i64::from(active_operation.is_none());
        for revision in 1..=last_intent_revision {
            let (ordinal, operation_id, payload, already_retired) = if let Some(record) =
                intents.next_if(|intent| intent.workflow_id == id && intent.revision == revision)
            {
                (record.ordinal, record.operation_id, record.payload, false)
            } else if let Some(record) =
                retired.next_if(|intent| intent.workflow_id == id && intent.revision == revision)
            {
                let completion = view
                    .consumed_event(&id, &completion_id(&record.operation_id))?
                    .filter(|event| {
                        event.revision == revision + 1 && record.matches_payload(&event.event)
                    })
                    .ok_or_else(|| corrupt(&id, "retired timer does not match its completion"))?;
                (record.ordinal, record.operation_id, completion.event, true)
            } else {
                return Err(corrupt(&id, "missing timer intent"));
            };
            if ordinal != 0 || !valid_id(&operation_id) {
                return Err(corrupt(&id, "invalid timer intent ID or ordinal"));
            }
            let Intent::Timer { due_unix_ns } =
                decode(INTENT_FORMAT, &id, revision, &operation_id, &payload)?;
            if already_retired {
                continue;
            }
            let consumed = view.consumed_event(&id, &completion_id(&operation_id))?;
            if revision == workflow.revision {
                if active_operation != Some(operation_id.as_str()) {
                    return Err(corrupt(&id, "head does not match the active timer intent"));
                }
                if consumed.is_some() {
                    return Err(corrupt(&id, "active timer already has a completion"));
                }
                pending = Some(Pending {
                    due_unix_ns,
                    payload,
                });
            } else if !consumed
                .is_some_and(|event| event.revision == revision + 1 && event.event == payload)
            {
                return Err(corrupt(&id, "timer completion does not match its intent"));
            }
        }
        if intents
            .peek()
            .is_some_and(|intent| intent.workflow_id == id)
            || retired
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
    if let Some(record) = retired.next() {
        return Err(corrupt(
            &record.workflow_id,
            "retired timer has no workflow",
        ));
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
            check_frame(workflow_id, operation_id, &state, &crate::validate_state)?;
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
    Migrate(PathBuf),
    Checkpoint,
    Restart,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<(PathBuf, Mode, bool)> {
    const USAGE: &str = "usage: --journal=PATH [--create | --start=ID | --migrate-from=PATH | --checkpoint] [--json], or --migration-descriptor";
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
            if let Some(value) = arg.as_encoded_bytes().strip_prefix(b"--migrate-from=") {
                if value.is_empty() {
                    return Err(USAGE.into());
                }
                // SAFETY: Split immediately after ASCII '='.
                mode = Some(Mode::Migrate(
                    unsafe { OsStr::from_encoded_bytes_unchecked(value) }.into(),
                ));
                continue;
            }
            mode = match arg.to_str() {
                Some("--create") => Some(Mode::Create),
                Some("--checkpoint") => Some(Mode::Checkpoint),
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

fn migrate(path: PathBuf, descriptor: PathBuf) -> Result<()> {
    let mut bytes = Vec::new();
    std::fs::File::open(descriptor)?
        .take(frame_upgrade::MAX_DESCRIPTOR_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let source = frame_upgrade::Source::parse(&bytes)?;
    let journal = journal::Journal::open(
        path,
        journal::Identity {
            program: &source.program,
            state_codec: source.state_codec(),
        },
    )?;
    journal.migrate(
        IDENTITY,
        |view| {
            recover_view(view, &|frame| source.validate(frame))
                .map(drop)
                .map_err(validation)
        },
        |head| {
            let rewrite = || -> Result<Vec<u8>> {
                let mut state: Head = decode(
                    HEAD_FORMAT,
                    &head.workflow_id,
                    head.revision,
                    "",
                    &head.state,
                )?;
                if let State::Parked { frame, .. } = &mut state.state {
                    *frame = source.migrate(frame)?;
                    encode(HEAD_FORMAT, &head.workflow_id, head.revision, "", &state)
                } else {
                    Ok(head.state.clone())
                }
            };
            rewrite().map_err(validation)
        },
        |view| {
            recover_view(view, &crate::validate_state)
                .map(drop)
                .map_err(validation)
        },
    )?;
    Ok(())
}

fn checkpoint(journal: &mut journal::Journal) -> Result<()> {
    let recovered = journal.recover()?;
    let mut operations = BTreeMap::<_, Vec<_>>::new();
    for intent in &recovered.intents {
        operations
            .entry(intent.workflow_id.as_str())
            .or_default()
            .push(intent);
    }
    let settled: Vec<Vec<_>> = recovered
        .workflows
        .iter()
        .map(|head| {
            operations
                .get(head.workflow_id.as_str())
                .into_iter()
                .flatten()
                .filter(|intent| intent.revision < head.revision)
                .map(|intent| intent.operation_id.as_str())
                .collect()
        })
        .collect();
    let checkpoints: Vec<_> = recovered
        .workflows
        .iter()
        .zip(&settled)
        .map(|(head, operations)| journal::Checkpoint {
            workflow_id: &head.workflow_id,
            expected_revision: head.revision,
            settled_operations: operations,
        })
        .collect();
    journal.compact(&checkpoints, |view| {
        recover_view(view, &crate::validate_state)
            .map(drop)
            .map_err(validation)
    })?;
    Ok(())
}

fn run(
    args: impl IntoIterator<Item = OsString>,
    mut stdin: impl Read,
    mut stdout: impl Write,
    mut stderr: impl Write,
) -> Result<bool> {
    let args: Vec<_> = args.into_iter().collect();
    if args.len() == 1 && args[0] == "--migration-descriptor" {
        writeln!(stdout, "{}", frame_upgrade::descriptor()?)?;
        stdout.flush()?;
        return Ok(true);
    }
    let (path, mode, json) = parse(args)?;
    match mode {
        Mode::Create => {
            journal::Journal::create(path, IDENTITY)?;
            return Ok(true);
        }
        Mode::Migrate(source) => {
            migrate(path, source)?;
            return Ok(true);
        }
        _ => {}
    }
    let mut journal = journal::Journal::open(path, IDENTITY)?;
    if matches!(mode, Mode::Checkpoint) {
        checkpoint(&mut journal)?;
        return Ok(true);
    }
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
