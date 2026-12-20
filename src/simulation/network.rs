//! The independent `network/1` model. The harness supplies all delays,
//! delivery faults and clock advancement; nothing touches the host network.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct NodeId(pub u64);

/// Stable within one network run, including across duplicate deliveries.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct MessageId {
    pub source: NodeId,
    /// One-based count of successful sends from this source.
    pub ordinal: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkError {
    NoCopies,
    ClockOverflow,
    ClockRewind { now: u64, requested: u64 },
    SendOrdinalOverflow { source: NodeId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryFault {
    None,
    Lose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Delivered,
    Lost,
    Partitioned,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryOutcome<T> {
    Delivered(Arc<T>),
    Lost,
    Partitioned,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery<T> {
    pub tick: u64,
    /// The send this attempt depends on.
    pub message: MessageId,
    /// Zero-based index into the send's list of delays.
    pub copy: usize,
    pub destination: NodeId,
    pub sent_at: u64,
    pub outcome: DeliveryOutcome<T>,
}

/// Due attempts are ordered by tick, source, send ordinal, then copy index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Attempt {
    pub tick: u64,
    pub message: MessageId,
    pub copy: usize,
}

struct PendingMessage<T> {
    sent_at: u64,
    destination: NodeId,
    payload: Arc<T>,
}

/// An in-memory, deterministic message network on a virtual clock.
pub struct Network<T> {
    now: u64,
    send_ordinals: BTreeMap<NodeId, u64>,
    partitions: BTreeSet<(NodeId, NodeId)>,
    pending: BTreeMap<Attempt, PendingMessage<T>>,
}

impl<T> Default for Network<T> {
    fn default() -> Self {
        Self {
            now: 0,
            send_ordinals: BTreeMap::new(),
            partitions: BTreeSet::new(),
            pending: BTreeMap::new(),
        }
    }
}

impl<T> Network<T> {
    pub fn now(&self) -> u64 {
        self.now
    }

    pub fn next_due(&self) -> Option<u64> {
        self.pending
            .first_key_value()
            .map(|(attempt, _)| attempt.tick)
    }

    /// Cut the link in both directions. Connectivity is checked at delivery.
    pub fn partition(&mut self, a: NodeId, b: NodeId) {
        self.partitions.insert(link(a, b));
    }

    /// Restore connectivity for future attempts. No attempt is recreated.
    pub fn heal(&mut self, a: NodeId, b: NodeId) {
        self.partitions.remove(&link(a, b));
    }

    /// Enqueue one copy at `now + delay` for each delay (at least one).
    /// Duplicates share the send's identity and payload. A protocol retry is
    /// a new send. Invalid requests enqueue nothing and spend no ordinal.
    pub fn send(
        &mut self,
        source: NodeId,
        destination: NodeId,
        payload: T,
        delays: &[u64],
    ) -> Result<MessageId, NetworkError> {
        let message = self.prepare_send(source, delays)?;
        self.enqueue(message, destination, payload, delays);
        Ok(message)
    }

    pub(super) fn prepare_send(
        &self,
        source: NodeId,
        delays: &[u64],
    ) -> Result<MessageId, NetworkError> {
        if delays.is_empty() {
            return Err(NetworkError::NoCopies);
        }
        if delays
            .iter()
            .any(|delay| self.now.checked_add(*delay).is_none())
        {
            return Err(NetworkError::ClockOverflow);
        }
        let ordinal = self
            .send_ordinals
            .get(&source)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(NetworkError::SendOrdinalOverflow { source })?;
        Ok(MessageId { source, ordinal })
    }

    /// Commit a prepared send with no intervening clock or ordinal change.
    pub(super) fn enqueue(
        &mut self,
        message: MessageId,
        destination: NodeId,
        payload: T,
        delays: &[u64],
    ) {
        let payload = Arc::new(payload);
        self.send_ordinals.insert(message.source, message.ordinal);
        for (copy, delay) in delays.iter().enumerate() {
            self.pending.insert(
                Attempt {
                    tick: self.now + delay,
                    message,
                    copy,
                },
                PendingMessage {
                    sent_at: self.now,
                    destination,
                    payload: Arc::clone(&payload),
                },
            );
        }
    }

    pub(super) fn due(&self, tick: u64) -> impl Iterator<Item = Attempt> + '_ {
        self.pending
            .keys()
            .copied()
            .take_while(move |attempt| attempt.tick == tick)
    }

    pub(super) fn has_copy(&self, message: MessageId, copy: usize) -> bool {
        self.pending
            .keys()
            .any(|attempt| (attempt.message, attempt.copy) == (message, copy))
    }

    pub(super) fn describe(&self, attempt: Attempt, fault: DeliveryFault) -> (NodeId, Disposition) {
        let destination = self.pending[&attempt].destination;
        (
            destination,
            self.disposition(attempt.message.source, destination, fault),
        )
    }

    fn disposition(
        &self,
        source: NodeId,
        destination: NodeId,
        fault: DeliveryFault,
    ) -> Disposition {
        if self.partitions.contains(&link(source, destination)) {
            Disposition::Partitioned
        } else if fault == DeliveryFault::Lose {
            Disposition::Lost
        } else {
            Disposition::Delivered
        }
    }

    /// Attempt one delivery no later than `through` (inclusive), advancing
    /// to its due tick. If none is due, advance to `through` without applying
    /// the fault. A partition takes precedence over a scripted loss; either
    /// outcome consumes the attempt. Equal-tick operations are explicit calls.
    pub fn step(
        &mut self,
        through: u64,
        fault: DeliveryFault,
    ) -> Result<Option<Delivery<T>>, NetworkError> {
        if through < self.now {
            return Err(NetworkError::ClockRewind {
                now: self.now,
                requested: through,
            });
        }
        let Some(next) = self.pending.first_entry() else {
            self.now = through;
            return Ok(None);
        };
        let attempt = *next.key();
        if attempt.tick > through {
            self.now = through;
            return Ok(None);
        }
        let pending = next.remove();
        self.now = attempt.tick;
        let outcome = match self.disposition(attempt.message.source, pending.destination, fault) {
            Disposition::Partitioned => DeliveryOutcome::Partitioned,
            Disposition::Lost => DeliveryOutcome::Lost,
            Disposition::Delivered => DeliveryOutcome::Delivered(pending.payload),
        };
        Ok(Some(Delivery {
            tick: attempt.tick,
            message: attempt.message,
            copy: attempt.copy,
            destination: pending.destination,
            sent_at: pending.sent_at,
            outcome,
        }))
    }
}

fn link(a: NodeId, b: NodeId) -> (NodeId, NodeId) {
    (a.min(b), a.max(b))
}
