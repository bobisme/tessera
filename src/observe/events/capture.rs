use super::{Application, Clock, Count, Domain, Event, Header, Id, Trailer, code};
use crate::{
    Graph,
    observe::{CapturePolicy, Classification, Dictionary, Mode, opaque_id},
};

const PRODUCER: u32 = 1;
const CLOCK: u32 = 1;
const CHANNEL: &str = "integer_metadata";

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
        let inventory = &self.dictionary.work;
        let index = inventory
            .binary_search_by_key(&(work as usize), |work| work.id)
            .ok()
            .filter(|&index| inventory[index].selected)
            .ok_or("event work was not selected")?;
        if self.completed[index] {
            return Err("event work already completed");
        }
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or("event sequence overflow")?;
        self.completed[index] = true;
        Ok(Event {
            id: Id {
                producer: PRODUCER,
                sequence: self.sequence,
            },
            kind: code::kind::ATTEMPT,
            invocation: work,
            work,
            attempt: 1,
            clock: CLOCK,
            tick: 0,
            links: Vec::new(),
            outcome: match outcome {
                OperationOutcome::Ok => code::outcome::OK,
                OperationOutcome::Failed => code::outcome::FAILED,
            },
        })
    }

    pub fn finish(self, application: Application, dropped: Count) -> Trailer {
        Trailer {
            sequences: [(
                PRODUCER,
                Count {
                    value: self.sequence,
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
