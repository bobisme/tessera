//! The ordered JSON envelope for a local integer metadata recording.
use super::{
    Application, Count, Domain, Event, Header, Id, Recording, Run, Trailer, code, decimal,
};
use crate::observe::{Dictionary, Mode, Policy, SlotType, WorkKind};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    io::{self, Write},
};

const VERSION: u32 = 1;
const CHANNEL: &str = "integer_metadata";

#[derive(Serialize)]
struct Envelope<'a> {
    version: u32,
    header: &'a Header,
    dictionary: &'a Dictionary,
    events: &'a [Event],
    trailer: &'a Trailer,
}

/// Serialize an already authorized recording. The destination and publication
/// policy belong to the caller.
pub fn write_trace(writer: impl Write, recording: &Recording) -> Result<(), &'static str> {
    serde_json::to_writer(
        Bounded {
            writer,
            remaining: super::MAX_BYTES,
        },
        &Envelope {
            version: VERSION,
            header: &recording.header,
            dictionary: &recording.dictionary,
            events: &recording.events,
            trailer: &recording.trailer,
        },
    )
    .map_err(|_| "cannot write trace data")
}

struct Bounded<W> {
    writer: W,
    remaining: usize,
}

impl<W: Write> Write for Bounded<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::Error::other("trace exceeds byte budget"));
        }
        let written = self.writer.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

#[derive(Debug, Serialize)]
pub struct TraceReport {
    pub complete: bool,
    pub application: Option<Application>,
    pub issues: BTreeSet<&'static str>,
    pub observed_events: usize,
    pub observed_attempts: Count,
    /// Unknown for an unsealed prefix, even if every observed sequence is contiguous.
    pub dropped: Option<Count>,
}

/// Check an already authorized local snapshot. Salvage accepts only an EOF
/// after an intact header and dictionary, and never trusts an unsealed trailer.
pub fn check_trace(bytes: &[u8], salvage: bool) -> Result<TraceReport, &'static str> {
    read_trace(bytes, salvage).map(|(_, _, report)| report)
}

pub(in crate::observe) fn read_trace(
    bytes: &[u8],
    salvage: bool,
) -> Result<(Run, Dictionary, TraceReport), &'static str> {
    if bytes.len() > super::MAX_BYTES {
        return Err("trace exceeds byte budget");
    }
    let mut json = Json(bytes);
    let (version, header, dictionary) = json.preamble().map_err(|error| match error {
        ReadError::Eof => "trace needs an intact header and dictionary",
        _ => error.into(),
    })?;
    if version != VERSION {
        return Err("unsupported trace version");
    }
    check_inventory(&header, &dictionary)?;

    let mut events = Vec::new();
    let (trailer, truncated) = match json.body(&mut events) {
        Ok(Some(trailer)) => (Some(trailer), false),
        Ok(None) if salvage => (None, false),
        Ok(None) => return Err(ReadError::Eof.into()),
        Err(ReadError::Eof) if salvage => (None, true),
        Err(error) => return Err(error.into()),
    };
    let run = Run {
        header,
        events,
        trailer,
        truncated,
        unknown_required: false,
    };
    check_prefix(&run, &dictionary)?;
    let report = trace_report(&run)?;
    Ok((run, dictionary, report))
}

pub(in crate::observe) fn trace_report(run: &Run) -> Result<TraceReport, &'static str> {
    let report = run.validate()?;
    let mut issues = report.issues;
    if run.truncated {
        issues.remove("truncated frame");
        issues.insert("truncated trace");
    }
    Ok(TraceReport {
        complete: report.complete,
        application: report.application,
        issues,
        observed_events: run.events.len(),
        observed_attempts: report.attempts,
        dropped: run
            .trailer
            .as_ref()
            .and_then(|trailer| trailer.loss.get(CHANNEL).copied()),
    })
}

fn check_inventory(header: &Header, dictionary: &Dictionary) -> Result<(), &'static str> {
    header.check_dictionary(dictionary)?;
    let opaque = |id: &str| {
        id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    if header.minor != 2
        || !opaque(&header.run)
        || !opaque(&header.dictionary)
        || header.channels.iter().map(String::as_str).ne([CHANNEL])
        || !header.filters.is_empty()
        || !header.permitted_fields.is_empty()
        || !header.required_features.is_empty()
        || header.producers.iter().ne([(&1, &1)])
        || header.clocks.len() != 1
        || header
            .clocks
            .get(&1)
            .is_none_or(|clock| clock.kind != Domain::Untimed)
    {
        return Err("unsupported trace header");
    }
    let spec = &dictionary.specialization;
    if dictionary.policy != Policy::Metadata
        || dictionary.sources.is_some()
        || dictionary.recipe_id.is_some()
        || dictionary.plan_id.is_some()
        || !dictionary
            .runtime
            .starts_with("tessera-integer-interpreter-v1/")
        || spec.id != 0
        || spec.entry.is_some()
        || spec.input != SlotType::IntVector
        || spec.mode != Mode::Optimized
        || spec.target != "cpu"
        || spec.numeric_policy != "checked_i64_finite_f64"
        || dictionary.slots.len() != dictionary.operations.len() + 1
    {
        return Err("unsupported trace dictionary");
    }
    check_references(dictionary)?;
    Ok(())
}

fn check_references(dictionary: &Dictionary) -> Result<(), &'static str> {
    use crate::observe::ContractKind::{Ensures, HelperEnsures, HelperRequires, Requires};
    let slots = &dictionary.slots;
    let valid_slots = slots.iter().enumerate().all(|(id, slot)| {
        slot.id == id
            && slot.producer == (id != 0).then_some(id)
            && (id != 0 || slot.ty == SlotType::IntVector)
    });
    let valid_ops = dictionary.operations.iter().enumerate().all(|(i, op)| {
        op.id == i + 1
            && op.specialization == 0
            && op.output == op.id
            && op.origin.is_none()
            && op.expansion.is_none_or(|id| id < dictionary.calls.len())
            && !op.kind.is_empty()
            && op.inputs.iter().all(|&slot| slot < op.output)
    });
    let valid_calls = dictionary.calls.iter().enumerate().all(|(id, call)| {
        call.id == id
            && call.origin.is_none()
            && call.parent.is_none_or(|parent| parent < id)
            && call.expansion <= id
    });
    let valid_contracts = dictionary.contracts.iter().enumerate().all(|(id, clause)| {
        let valid_slot = match clause.kind {
            Requires => clause.slot == Some(0),
            Ensures => clause.slot.is_some_and(|slot| slot < slots.len()),
            HelperRequires | HelperEnsures => clause.slot.is_none(),
        };
        clause.id == id && clause.origin.is_none() && valid_slot
    });
    let mut selected_ops = BTreeSet::new();
    let mut selected_clauses = BTreeSet::new();
    let valid_work = dictionary.work.iter().all(|work| {
        match (work.kind, work.contract, work.operations.as_slice()) {
            (WorkKind::CheckRequires | WorkKind::CheckEnsures, Some(id), []) => {
                let kind = if work.kind == WorkKind::CheckRequires {
                    Requires
                } else {
                    Ensures
                };
                work.selected
                    && work.id == crate::observe::clause_work_id(dictionary.operations.len(), id)
                    && dictionary
                        .contracts
                        .get(id)
                        .is_some_and(|clause| clause.kind == kind)
                    && selected_clauses.insert(id)
            }
            (WorkKind::CheckRequires | WorkKind::CheckEnsures, _, _) => false,
            (_, None, [op]) => {
                (1..slots.len()).contains(op)
                    && work.id
                        == crate::observe::node_work_id(*op, work.kind != WorkKind::Interpret)
                    && (!work.selected || selected_ops.insert(*op))
            }
            _ => false,
        }
    });
    let expected_clauses = dictionary
        .contracts
        .iter()
        .filter(|clause| clause.slot.is_some())
        .count();
    if !valid_slots
        || !valid_ops
        || !valid_calls
        || !valid_contracts
        || !valid_work
        || !dictionary
            .work
            .iter()
            .map(|work| work.id)
            .is_sorted_by(|a, b| a < b)
        || selected_ops.len() != dictionary.operations.len()
        || selected_clauses.len() != expected_clauses
        || dictionary.results.iter().any(|&slot| slot >= slots.len())
    {
        return Err("invalid trace dictionary references");
    }
    Ok(())
}

fn check_prefix(run: &Run, dictionary: &Dictionary) -> Result<(), &'static str> {
    use code::{kind as k, outcome as o};
    let selected = || dictionary.work.iter().filter(|work| work.selected);
    let mut requires = selected()
        .filter(|work| work.kind == WorkKind::CheckRequires)
        .peekable();
    let mut body = selected()
        .filter(|work| work.contract.is_none())
        .chain(selected().filter(|work| work.kind == WorkKind::CheckEnsures));
    let mut admitted = false;
    let mut failure = None;
    for (index, event) in run.events.iter().enumerate() {
        let valid = if event.kind == k::ADMISSION {
            let expected = failure.unwrap_or(o::OK);
            let valid = !admitted
                && (failure.is_some() || requires.peek().is_none())
                && event.outcome == expected
                && event.work == 0
                && event.invocation == 0
                && event.attempt == 0;
            admitted = true;
            valid
        } else {
            let next = if admitted {
                body.next()
            } else {
                requires.next()
            };
            event.kind == k::ATTEMPT
                && failure.is_none()
                && event.invocation == event.work
                && event.attempt == 1
                && next.is_some_and(|work| work.id == event.work as usize)
        };
        if !valid
            || event.id.producer != 1
            || event.id.sequence != index as u64 + 1
            || event.clock != 1
            || event.tick != 0
            || !event.links.is_empty()
            || !matches!(
                event.outcome,
                o::OK
                    | o::ARITHMETIC
                    | o::BOUNDS
                    | o::PREDICATE_EVALUATION
                    | o::PRECONDITION
                    | o::POSTCONDITION
                    | o::UNKNOWN_FAILURE
            )
        {
            return Err("invalid trace event");
        }
        if event.outcome != o::OK {
            failure = Some(event.outcome);
        }
    }
    if let Some(trailer) = &run.trailer {
        let (Some(sequence), Some(loss)) = (trailer.sequences.get(&1), trailer.loss.get(CHANNEL))
        else {
            return Err("invalid trace trailer inventory");
        };
        if trailer.sequences.len() != 1
            || trailer.loss.len() != 1
            || sequence.overflow
            || loss.overflow
            || sequence.value > selected().count() as u64 + 1
            || (failure.is_some() && admitted && loss.value != 0)
            || sequence.value.checked_sub(run.events.len() as u64) != Some(loss.value)
            || (failure.is_some() && matches!(trailer.application, Application::Ok))
            || matches!(trailer.application, Application::Unknown)
            || (trailer.collection_complete
                && (!admitted
                    || loss.value != 0
                    || failure.is_some() != matches!(trailer.application, Application::Failed)
                    || (failure.is_none() && body.next().is_some())))
        {
            return Err("invalid trace trailer");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonEvent {
    producer: u32,
    #[serde(with = "decimal")]
    sequence: u64,
    kind: u32,
    invocation: u32,
    work: u32,
    attempt: u32,
    clock: u32,
    #[serde(with = "decimal")]
    tick: u64,
    links: Vec<(u32, Id)>,
    outcome: u32,
}

struct Json<'a>(&'a [u8]);

#[derive(Clone, Copy)]
enum ReadError {
    Eof,
    Invalid,
    EventLimit,
}

impl From<ReadError> for &'static str {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Eof => "unsealed trace; use --salvage to read a valid prefix",
            ReadError::Invalid => "invalid trace JSON",
            ReadError::EventLimit => "trace exceeds event budget",
        }
    }
}

impl Json<'_> {
    fn space(&mut self) {
        while let [b' ' | b'\n' | b'\t' | b'\r', rest @ ..] = self.0 {
            self.0 = rest;
        }
    }

    fn token(&mut self, token: &[u8]) -> Result<(), ReadError> {
        self.space();
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            Ok(())
        } else if token.starts_with(self.0) {
            Err(ReadError::Eof)
        } else {
            Err(ReadError::Invalid)
        }
    }

    fn value<T: DeserializeOwned>(&mut self) -> Result<T, ReadError> {
        // Detect truncation from the JSON syntax before checking field types.
        // Typed decoding can reject a partial map key as a wrong type.
        let mut stream = serde_json::Deserializer::from_slice(self.0)
            .into_iter::<&serde_json::value::RawValue>();
        let value = match stream.next() {
            Some(Ok(value)) => value,
            None => return Err(ReadError::Eof),
            Some(Err(error)) if error.is_eof() => return Err(ReadError::Eof),
            Some(Err(_)) => return Err(ReadError::Invalid),
        };
        self.0 = &self.0[stream.byte_offset()..];
        serde_json::from_str(value.get()).map_err(|_| ReadError::Invalid)
    }

    fn key(&mut self, key: &str) -> Result<(), ReadError> {
        if self.value::<String>()? != key {
            return Err(ReadError::Invalid);
        }
        self.token(b":")
    }

    fn preamble(&mut self) -> Result<(u32, Header, Dictionary), ReadError> {
        self.token(b"{")?;
        self.key("version")?;
        let version = self.value()?;
        self.token(b",")?;
        self.key("header")?;
        let header = self.value()?;
        self.token(b",")?;
        self.key("dictionary")?;
        Ok((version, header, self.value()?))
    }

    fn body(&mut self, events: &mut Vec<Event>) -> Result<Option<Trailer>, ReadError> {
        self.token(b",")?;
        self.key("events")?;
        self.token(b"[")?;
        self.space();
        if !self.0.starts_with(b"]") {
            loop {
                if events.len() == super::wire::MAX_EVENTS {
                    return Err(ReadError::EventLimit);
                }
                let event: JsonEvent = self.value()?;
                events.push(Event {
                    id: Id {
                        producer: event.producer,
                        sequence: event.sequence,
                    },
                    kind: event.kind,
                    invocation: event.invocation,
                    work: event.work,
                    attempt: event.attempt,
                    clock: event.clock,
                    tick: event.tick,
                    links: event.links,
                    outcome: event.outcome,
                });
                self.space();
                if self.0.starts_with(b"]") {
                    break;
                }
                self.token(b",")?;
            }
        }
        self.token(b"]")?;
        self.space();
        let trailer = if self.0.starts_with(b"}") {
            None
        } else {
            self.token(b",")?;
            self.key("trailer")?;
            Some(self.value()?)
        };
        self.token(b"}")?;
        self.space();
        if !self.0.is_empty() {
            return Err(ReadError::Invalid);
        }
        Ok(trailer)
    }
}
