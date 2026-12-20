use super::{Application, Clock, Count, Domain, Event, Header, Id, Trailer, code};
use crate::{
    ExecutionFailure, FailureClass, Graph, RunOutput, Value,
    observe::{CapturePolicy, Classification, Dictionary, Mode, opaque_id},
};

const PRODUCER: u32 = 1;
const CLOCK: u32 = 1;
const CHANNEL: &str = "integer_metadata";

pub(in crate::observe) fn metadata_outcome(failure: Option<FailureClass>) -> u32 {
    use code::outcome::*;
    match failure {
        None => OK,
        Some(FailureClass::Arithmetic) => ARITHMETIC,
        Some(FailureClass::Bounds) => BOUNDS,
        Some(FailureClass::PredicateEvaluation) => PREDICATE_EVALUATION,
        Some(FailureClass::Precondition) => PRECONDITION,
        Some(FailureClass::Postcondition) => POSTCONDITION,
        Some(_) => UNKNOWN_FAILURE,
    }
}

/// A policy-bound producer of untimed integer-graph evidence. It does not
/// attach to the interpreter, own an event buffer or choose where to write.
pub struct MetadataCapture {
    dictionary: Dictionary,
    header: Header,
    sequence: u64,
    completed: Vec<bool>,
}

#[derive(Clone, Copy, Debug)]
pub enum OperationOutcome {
    Ok,
    Failed,
}

impl MetadataCapture {
    /// `classification` applies to the whole metadata view, including the
    /// inventory, operation presence, outcomes, counts and termination. If
    /// sensitive data controls any of those fields, withhold the whole run
    /// instead of leaving revealing gaps or counts. Raw inputs and diagnostic
    /// text are never part of this view, regardless of their classification.
    pub fn new(
        graph: &Graph,
        mode: Mode,
        policy: CapturePolicy,
        classification: Classification,
    ) -> Result<Self, String> {
        policy.check_metadata(classification)?;
        let dictionary = graph.execution_dictionary(mode)?;
        Self::with_dictionary(dictionary)
    }

    fn with_dictionary(dictionary: Dictionary) -> Result<Self, String> {
        let work = dictionary
            .work
            .iter()
            .map(|work| {
                let ops = work.operations.iter().copied().map(u32::try_from);
                Ok((u32::try_from(work.id)?, ops.collect::<Result<_, _>>()?))
            })
            .collect::<Result<_, std::num::TryFromIntError>>()
            .map_err(|_| "event work inventory overflow")?;
        let header = Header {
            major: 1,
            minor: 1,
            dictionary: dictionary.id.clone(),
            run: opaque_id()?,
            channels: [CHANNEL.into()].into(),
            filters: Vec::new(),
            permitted_fields: Default::default(),
            required_features: Vec::new(),
            producers: [(PRODUCER, CLOCK)].into(),
            clocks: [(
                CLOCK,
                Clock {
                    kind: Domain::Untimed,
                    unit: "none".into(),
                    epoch: None,
                },
            )]
            .into(),
            work,
        };
        Ok(Self {
            completed: vec![false; dictionary.work.len()],
            dictionary,
            header,
            sequence: 0,
        })
    }

    pub fn dictionary(&self) -> &Dictionary {
        &self.dictionary
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Emit one completed attempt at a selected work site. Each selected
    /// integer graph site can run once per graph execution. Report a generic
    /// outcome here and return the application diagnostic on its own path.
    pub fn completed(
        &mut self,
        work: u32,
        outcome: OperationOutcome,
    ) -> Result<Event, &'static str> {
        self.work_event(
            work,
            match outcome {
                OperationOutcome::Ok => code::outcome::OK,
                OperationOutcome::Failed => code::outcome::FAILED,
            },
        )
    }

    fn work_event(&mut self, work: u32, outcome: u32) -> Result<Event, &'static str> {
        let inventory = &self.dictionary.work;
        let index = inventory
            .binary_search_by_key(&(work as usize), |work| work.id)
            .ok()
            .filter(|&index| inventory[index].selected)
            .ok_or("event work was not selected")?;
        if self.completed[index] {
            return Err("event work already completed");
        }
        let event = self.event(code::kind::ATTEMPT, work, 1, outcome)?;
        self.completed[index] = true;
        Ok(event)
    }

    fn event(
        &mut self,
        kind: u32,
        work: u32,
        attempt: u32,
        outcome: u32,
    ) -> Result<Event, &'static str> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or("event sequence overflow")?;
        Ok(Event {
            id: Id {
                producer: PRODUCER,
                sequence: self.sequence,
            },
            kind,
            invocation: work,
            work,
            attempt,
            clock: CLOCK,
            tick: 0,
            links: Vec::new(),
            outcome,
        })
    }

    pub fn finish(self, application: Application, dropped: Count) -> Trailer {
        Self::trailer(self.sequence, application, dropped)
    }

    fn trailer(sequence: u64, application: Application, dropped: Count) -> Trailer {
        Trailer {
            sequences: [(
                PRODUCER,
                Count {
                    value: sequence,
                    overflow: false,
                },
            )]
            .into(),
            loss: [(CHANNEL.into(), dropped)].into(),
            collection_complete: dropped.value == 0 && !dropped.overflow,
            application,
        }
    }
}

/// A caller-owned, single-run buffer bound to the graph and mode used to
/// build its authorized inventory. Full buffers retain their earliest events.
pub struct MetadataRecorder<'g> {
    graph: &'g Graph,
    capture: MetadataCapture,
    events: Vec<Event>,
    limit: usize,
    dropped: Count,
    producer_failed: bool,
}

/// The metadata from one graph execution. Inspect `trailer.collection_complete`
/// separately from the application result; the event list may be a prefix.
pub struct Recording {
    pub dictionary: Dictionary,
    pub header: Header,
    pub events: Vec<Event>,
    pub trailer: Trailer,
}

impl<'g> MetadataRecorder<'g> {
    /// The classification covers the static inventory and all runtime metadata,
    /// including information that controls the existence and outcome of attempts.
    /// Authorization is checked before building the inventory or allocating the
    /// buffer. The event limit may be zero; it excludes the dictionary and
    /// trailer, and is capped by the wire reader's event limit.
    pub fn new(
        graph: &'g Graph,
        mode: Mode,
        policy: CapturePolicy,
        classification: Classification,
        event_capacity: usize,
    ) -> Result<Self, String> {
        let capture = MetadataCapture::new(graph, mode, policy, classification)?;
        Self::with_capture(graph, capture, event_capacity)
    }

    // Internal: the dictionary was built from this exact lowered graph.
    pub(in crate::observe) fn with_dictionary(
        graph: &'g Graph,
        dictionary: Dictionary,
        event_capacity: usize,
    ) -> Result<Self, String> {
        Self::with_capture(
            graph,
            MetadataCapture::with_dictionary(dictionary)?,
            event_capacity,
        )
    }

    fn with_capture(
        graph: &'g Graph,
        mut capture: MetadataCapture,
        event_capacity: usize,
    ) -> Result<Self, String> {
        capture.header.minor = 2;
        let limit = event_capacity
            .min(super::wire::MAX_EVENTS)
            .min(capture.dictionary.work.len() + 1);
        let mut events = Vec::new();
        events
            .try_reserve_exact(limit)
            .map_err(|_| "observation buffer unavailable")?;
        Ok(Self {
            graph,
            capture,
            events,
            limit,
            dropped: Count::default(),
            producer_failed: false,
        })
    }

    /// Runs the bound graph once. The recording is returned for both success
    /// and checked failure. Application fields and diagnostics are separate
    /// from the recording. Reference mode does not collect display values.
    pub fn run_with<T>(
        self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> (Result<RunOutput<T>, ExecutionFailure>, Recording) {
        self.run_counting(input, encode, |_, _| {})
    }

    pub(crate) fn run_counting<T>(
        mut self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
        mut count: impl FnMut(usize, crate::observe::Progress),
    ) -> (Result<RunOutput<T>, ExecutionFailure>, Recording) {
        let graph = self.graph;
        let optimize = self.capture.dictionary.specialization.mode == Mode::Optimized;
        let values = graph.execute_recording(input, optimize, |work, progress| {
            count(work, progress);
            if let crate::observe::Progress::Finished(failure) = progress {
                self.record(work, failure);
            }
        });
        let application = if values.is_ok() {
            Application::Ok
        } else {
            Application::Failed
        };
        let mut trailer =
            MetadataCapture::trailer(self.capture.sequence, application, self.dropped);
        trailer.collection_complete &= !self.producer_failed;
        let recording = Recording {
            dictionary: self.capture.dictionary,
            header: self.capture.header,
            events: self.events,
            trailer,
        };
        let output = values.map(|values| RunOutput {
            trace: Vec::new(),
            fields: graph.encode_fields(&values, encode),
        });
        (output, recording)
    }

    fn record(&mut self, work: usize, failure: Option<FailureClass>) {
        let outcome = metadata_outcome(failure);
        let event = if work == 0 {
            self.capture.event(code::kind::ADMISSION, 0, 0, outcome)
        } else {
            // MetadataCapture already checked the entire work inventory.
            self.capture.work_event(work as u32, outcome)
        };
        match event {
            Ok(event) if self.events.len() < self.limit => self.events.push(event),
            Ok(_) => self.dropped.add(1),
            Err(_) => self.producer_failed = true,
        }
    }
}
