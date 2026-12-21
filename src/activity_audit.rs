//! Metadata queries over the records that drive `Activities` recovery.

use crate::{
    journal::AuditEventRow,
    workflow_activities::{
        Activities, Attempt, Error, Operation, OperatorResolution, Outcome, Request, Resolution,
    },
    workflow_audit::{
        Access, EventKind, EventRef, MAX_TRACE_EVENTS, Phase, Refusal, Selector, SourceSite,
        TraceView,
    },
};
use serde::Serialize;

/// Key for the host's trusted source map. `step` is the logical name stored
/// by `Activities`, and `program` is the pinned journal identity.
pub struct SiteKey<'a> {
    pub program: &'a str,
    pub step: &'a str,
    pub compensation: bool,
}

#[derive(Debug, Serialize)]
pub struct View {
    pub workflow_id: String,
    pub source: SourceSite,
    pub journal: Vec<EventRef>,
    pub trace: Result<TraceView, Refusal>,
}

/// Query the live activity journal. Use the logical workflow ID originally
/// passed to `Activities::start`; each activity is stored internally under
/// its operation ID. Attempt IDs are the decimal strings of `Attempt::number`.
///
/// `resolve_source` must consult a host-owned map of public source sites for
/// this program. It runs only for an authorized, existing selection.
pub fn query(
    activities: &mut Activities,
    access: &Access<'_>,
    selector: Selector<'_>,
    resolve_source: impl FnOnce(SiteKey<'_>) -> Option<SourceSite>,
    trace: Option<&ActivityTrace>,
) -> Result<View, Refusal> {
    access.check_journal(selector.workflow_id)?;
    let operation = load(activities, selector.workflow_id, selector.operation_id)?;
    let (program, journal) = activities.audit_context();
    let rows = journal
        .events_after(&operation.id, 0)
        .map_err(|_| Refusal::Storage)?;
    let mut active_attempt = 0;
    let mut committed = Vec::new();
    for row in rows {
        let event = event_ref(&operation, &row, active_attempt)?;
        if let EventKind::Attempt {
            phase: Phase::Started,
            ..
        } = &event.kind
        {
            active_attempt += 1;
        }
        if event.matches(&selector) {
            committed.push(event);
        }
    }
    if active_attempt as usize != operation.attempts.len() {
        return Err(Refusal::Invalid);
    }
    if selector.attempt_id.is_some() && committed.len() == 1 {
        return Err(Refusal::Missing);
    }
    let source = resolve_source(SiteKey {
        program,
        step: &operation.step,
        compensation: operation.compensates.is_some(),
    })
    .ok_or(Refusal::Unlinked)?;
    let trace = if !access.allows_trace() {
        Err(Refusal::Denied)
    } else {
        trace
            .filter(|trace| {
                trace.workflow_id == operation.workflow_id && trace.operation_id == operation.id
            })
            .map(|trace| TraceView {
                events: trace
                    .events
                    .iter()
                    .filter(|event| {
                        committed
                            .binary_search_by_key(&event.revision, |row| row.revision)
                            .is_ok_and(|index| committed[index] == **event)
                    })
                    .cloned()
                    .collect(),
                dropped: trace.dropped,
            })
            .ok_or(Refusal::Missing)
    };
    Ok(View {
        workflow_id: operation.workflow_id,
        source,
        journal: committed,
        trace,
    })
}

/// Bounded diagnostics for one activity. The host may observe the newest
/// revision after each successful operation call, or omit diagnostics
/// entirely. Retaining or dropping observations never writes the journal.
pub struct ActivityTrace {
    workflow_id: String,
    operation_id: String,
    capacity: usize,
    events: Vec<EventRef>,
    latest: Option<i64>,
    dropped: u64,
}

impl ActivityTrace {
    pub fn new(workflow_id: &str, operation_id: &str, capacity: usize) -> Self {
        let capacity = capacity.min(MAX_TRACE_EVENTS);
        Self {
            workflow_id: workflow_id.into(),
            operation_id: operation_id.into(),
            capacity,
            events: Vec::with_capacity(capacity),
            latest: None,
            dropped: 0,
        }
    }

    /// Observe the current committed revision once. Missed revisions between
    /// observations and capacity overflow contribute to the loss count. This
    /// does not backfill earlier observations on reopen.
    pub fn observe(
        &mut self,
        activities: &mut Activities,
        access: &Access<'_>,
    ) -> Result<(), Refusal> {
        access.check_journal(&self.workflow_id)?;
        if !access.allows_trace() {
            return Err(Refusal::Denied);
        }
        let operation = load(activities, &self.workflow_id, &self.operation_id)?;
        if self
            .latest
            .is_some_and(|latest| latest >= operation.revision)
        {
            return Ok(());
        }
        let (_, journal) = activities.audit_context();
        let rows = journal
            .events_after(&operation.id, operation.revision - 1)
            .map_err(|_| Refusal::Storage)?;
        let [row] = rows.as_slice() else {
            return Err(Refusal::Invalid);
        };
        let active_attempt = operation.attempts.len() as u32;
        let previous_attempt = if row.id.starts_with("begin/") {
            active_attempt.checked_sub(1).ok_or(Refusal::Invalid)?
        } else {
            active_attempt
        };
        let event = event_ref(&operation, row, previous_attempt)?;
        if let Some(latest) = self.latest.replace(operation.revision) {
            self.dropped = self
                .dropped
                .saturating_add((operation.revision - latest - 1) as u64);
        }
        if self.events.len() == self.capacity {
            self.dropped = self.dropped.saturating_add(1);
        } else {
            self.events.push(event);
        }
        Ok(())
    }

    pub fn discard(&mut self) {
        self.dropped = self.dropped.saturating_add(self.events.len() as u64);
        self.events.clear();
    }
}

fn load(
    activities: &mut Activities,
    workflow_id: &str,
    operation_id: &str,
) -> Result<Operation, Refusal> {
    activities
        .get(operation_id)
        .map_err(|error| match error {
            Error::Journal(_) => Refusal::Storage,
            _ => Refusal::Invalid,
        })?
        .filter(|operation| operation.workflow_id == workflow_id)
        .ok_or(Refusal::Missing)
}

fn event_ref(
    operation: &Operation,
    row: &AuditEventRow,
    active_attempt: u32,
) -> Result<EventRef, Refusal> {
    let decode_error = |_| Refusal::Invalid;
    let kind = if row.revision == 1 && row.id == "intent" {
        let request: Request = serde_json::from_slice(&row.bytes).map_err(decode_error)?;
        if request != operation.request {
            return Err(Refusal::Invalid);
        }
        EventKind::Intent { ordinal: 0 }
    } else {
        let (name, suffix) = row.id.split_once('/').ok_or(Refusal::Invalid)?;
        let (number, phase) = match name {
            "begin" => {
                let number = active_attempt.checked_add(1).ok_or(Refusal::Invalid)?;
                let attempt: Attempt = serde_json::from_slice(&row.bytes).map_err(decode_error)?;
                if suffix != number.to_string()
                    || operation
                        .attempts
                        .get(active_attempt as usize)
                        .map(|entry| &entry.attempt)
                        != Some(&attempt)
                {
                    return Err(Refusal::Invalid);
                }
                (number, Phase::Started)
            }
            "reply" => {
                let index = active_attempt.checked_sub(1).ok_or(Refusal::Invalid)? as usize;
                let outcome: Outcome = serde_json::from_slice(&row.bytes).map_err(decode_error)?;
                if suffix != active_attempt.to_string()
                    || operation
                        .attempts
                        .get(index)
                        .and_then(|entry| entry.outcome.as_ref())
                        != Some(&outcome)
                {
                    return Err(Refusal::Invalid);
                }
                (active_attempt, Phase::Observed)
            }
            "reconcile" => {
                let _: Resolution = serde_json::from_slice(&row.bytes).map_err(decode_error)?;
                if suffix != (row.revision - 1).to_string() {
                    return Err(Refusal::Invalid);
                }
                (active_attempt, Phase::Reconciled)
            }
            "operator" => {
                let resolution: OperatorResolution =
                    serde_json::from_slice(&row.bytes).map_err(decode_error)?;
                if suffix != resolution.event_id
                    || !operation.operator_resolutions.contains(&resolution)
                {
                    return Err(Refusal::Invalid);
                }
                (active_attempt, Phase::Reconciled)
            }
            _ => return Err(Refusal::Invalid),
        };
        if number == 0 {
            return Err(Refusal::Invalid);
        }
        EventKind::Attempt {
            attempt_id: number.to_string(),
            phase,
        }
    };
    Ok(EventRef {
        revision: row.revision,
        operation_id: operation.id.clone(),
        kind,
    })
}
