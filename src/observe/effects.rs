//! Bounded, owner-local observations of ordered effects and simulated handoffs.
use super::collection::{MAX_DETAIL_BYTES_PER_SECOND, MAX_DETAIL_RECORDS_PER_SECOND};
use super::{CapturePolicy, Classification};
use crate::{
    modules::{Capability, IoError, ProviderError},
    random::RandomError,
};
use std::{collections::VecDeque, num::NonZeroU64, time::Instant};

pub const MAX_PENDING: usize = MAX_DETAIL_RECORDS_PER_SECOND;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// Monotonic time since the collector opened.
    HostNanoseconds(u64),
    /// Monotonic time since the attached world started at tick zero.
    VirtualNanoseconds(u64),
}

impl Clock {
    fn tick(self) -> u64 {
        match self {
            Self::HostNanoseconds(tick) | Self::VirtualNanoseconds(tick) => tick,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Denied,
    NotFound,
    Unavailable,
    InvalidLimit,
    LimitExceeded,
    InvalidUtf8,
    NoProgress,
    Interrupted,
    CommitDurabilityUnknown,
    BrokenPipe,
    InvalidText,
    InvalidName,
    RootedChild,
    Exhausted,
    Aborted,
    MissingProvider,
    DiskFull,
    Closed,
    Protocol,
    TimedOut,
}

impl Outcome {
    pub(crate) fn provider<T>(result: &Result<T, ProviderError>) -> Self {
        match result {
            Ok(_) => Self::Ok,
            Err(ProviderError::Modeled(IoError::Denied)) => Self::Denied,
            Err(ProviderError::Modeled(IoError::NotFound)) => Self::NotFound,
            Err(ProviderError::Modeled(IoError::Unavailable)) => Self::Unavailable,
            Err(ProviderError::Modeled(IoError::InvalidLimit)) => Self::InvalidLimit,
            Err(ProviderError::Modeled(IoError::LimitExceeded)) => Self::LimitExceeded,
            Err(ProviderError::Modeled(IoError::InvalidUtf8(_))) => Self::InvalidUtf8,
            Err(ProviderError::Modeled(IoError::NoProgress)) => Self::NoProgress,
            Err(ProviderError::Modeled(IoError::Interrupted)) => Self::Interrupted,
            Err(ProviderError::Modeled(IoError::CommitDurabilityUnknown)) => {
                Self::CommitDurabilityUnknown
            }
            Err(ProviderError::Modeled(IoError::BrokenPipe)) => Self::BrokenPipe,
            Err(ProviderError::Modeled(IoError::InvalidText)) => Self::InvalidText,
            Err(ProviderError::Modeled(IoError::InvalidName)) => Self::InvalidName,
            Err(ProviderError::Modeled(IoError::RootedChild)) => Self::RootedChild,
            Err(ProviderError::Modeled(IoError::DiskFull)) => Self::DiskFull,
            Err(ProviderError::Modeled(IoError::Closed)) => Self::Closed,
            Err(ProviderError::Modeled(IoError::Protocol)) => Self::Protocol,
            Err(ProviderError::Modeled(IoError::TimedOut)) => Self::TimedOut,
            Err(ProviderError::Abort(_)) => Self::Aborted,
        }
    }

    pub(crate) fn seed(result: &Result<Result<u64, RandomError>, crate::ExecutionFailure>) -> Self {
        match result {
            Ok(Ok(_)) => Self::Ok,
            Ok(Err(RandomError::Denied)) => Self::Denied,
            Ok(Err(RandomError::Unavailable)) => Self::Unavailable,
            Ok(Err(RandomError::Exhausted)) => Self::Exhausted,
            Err(_) => Self::Aborted,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Call(Capability),
    Attempt {
        call: u64,
        retry_of: Option<u64>,
        started: Clock,
        outcome: Outcome,
    },
    /// The interpreter allocated the shared result of a provider read.
    AllocatedReadResult {
        call: u64,
        attempt: Option<u64>,
    },
    /// A mutation or output operation reported success. No durability claim.
    Committed {
        call: u64,
        attempt: Option<u64>,
    },
    Returned {
        call: u64,
        outcome: Outcome,
    },
    TimerEnqueued,
    TimerDelivered {
        enqueue: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub sequence: u64,
    pub clock: Clock,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub unsampled_calls: u64,
    pub capacity_drops: u64,
    pub rate_drops: u64,
    /// First and last one-second windows with rate loss in each domain.
    /// Intermediate windows need not have lost any records.
    pub host_rate_loss_windows: Option<(u64, u64)>,
    pub virtual_rate_loss_windows: Option<(u64, u64)>,
    pub stopped_drops: u64,
    pub id_drops: u64,
    pub overflow: bool,
    pub sink_failed: bool,
}

fn add(counter: &mut u64, increment: u64, overflow: &mut bool) {
    match counter.checked_add(increment) {
        Some(total) => *counter = total,
        None => {
            *counter = u64::MAX;
            *overflow = true;
        }
    }
}

/// No I/O or delivery callbacks occur during execution. Inspect and
/// acknowledge records outside the application; a stalled sink drops records.
pub struct EffectTrace {
    pending: VecDeque<Record>,
    capacity: usize,
    every: NonZeroU64,
    until_sample: u64,
    next_sequence: u64,
    host_epoch: Instant,
    host_window: (u64, usize),
    virtual_window: (u64, usize),
    health: Health,
}

impl EffectTrace {
    /// Capture the first call and every `every`th call thereafter, including
    /// all its attempts. Classification must cover presence, timing,
    /// outcomes and loss as well as the static operation kinds.
    pub fn new(
        policy: CapturePolicy,
        classification: Classification,
        capacity: usize,
        every: NonZeroU64,
    ) -> Result<Self, &'static str> {
        policy.check_metadata(classification)?;
        if capacity > MAX_PENDING {
            return Err("effect observation capacity exceeds limit");
        }
        Ok(Self {
            pending: VecDeque::with_capacity(capacity),
            capacity,
            every,
            until_sample: 0,
            next_sequence: 0,
            host_epoch: Instant::now(),
            host_window: (0, 0),
            virtual_window: (0, 0),
            health: Health::default(),
        })
    }

    pub fn pending(&self) -> impl ExactSizeIterator<Item = &Record> {
        self.pending.iter()
    }

    pub fn acknowledge(&mut self, count: usize) {
        self.pending.drain(..count.min(self.pending.len()));
    }

    pub fn health(&self) -> Health {
        self.health
    }

    pub fn sink_failed(&mut self) {
        self.health.sink_failed = true;
        add(
            &mut self.health.stopped_drops,
            self.pending.len() as u64,
            &mut self.health.overflow,
        );
        self.pending.clear();
    }

    pub(crate) fn clock(&self, virtual_tick: Option<u64>) -> Clock {
        match virtual_tick {
            Some(tick) => Clock::VirtualNanoseconds(tick),
            None => Clock::HostNanoseconds(
                u64::try_from(self.host_epoch.elapsed().as_nanos()).unwrap_or(u64::MAX),
            ),
        }
    }

    pub(crate) fn record(&mut self, clock: Clock, kind: Kind) -> Option<u64> {
        let health = &mut self.health;
        let Some(sequence) = self.next_sequence.checked_add(1) else {
            add(&mut health.id_drops, 1, &mut health.overflow);
            return None;
        };
        self.next_sequence = sequence;
        if health.sink_failed {
            add(&mut health.stopped_drops, 1, &mut health.overflow);
        } else if self.pending.len() == self.capacity {
            add(&mut health.capacity_drops, 1, &mut health.overflow);
        } else {
            let second = clock.tick() / 1_000_000_000;
            let ((previous, count), loss_windows) = match clock {
                Clock::HostNanoseconds(_) => {
                    (&mut self.host_window, &mut health.host_rate_loss_windows)
                }
                Clock::VirtualNanoseconds(_) => (
                    &mut self.virtual_window,
                    &mut health.virtual_rate_loss_windows,
                ),
            };
            if *previous != second {
                *previous = second;
                *count = 0;
            }
            if *count == MAX_DETAIL_RECORDS_PER_SECOND {
                add(&mut health.rate_drops, 1, &mut health.overflow);
                loss_windows.get_or_insert((second, second)).1 = second;
            } else {
                *count += 1;
                self.pending.push_back(Record {
                    sequence,
                    clock,
                    kind,
                });
            }
        }
        Some(sequence)
    }

    pub(crate) fn call(
        &mut self,
        capability: Capability,
        virtual_tick: Option<u64>,
    ) -> Option<Attempts<'_>> {
        if self.until_sample != 0 {
            self.until_sample -= 1;
            add(
                &mut self.health.unsampled_calls,
                1,
                &mut self.health.overflow,
            );
            return None;
        }
        self.until_sample = self.every.get() - 1;
        let call = self.record(self.clock(virtual_tick), Kind::Call(capability))?;
        Some(Attempts {
            trace: self,
            call,
            virtual_tick,
            last: None,
        })
    }
}

/// A call whose task waits, and which goes on in a later attempt.
pub(crate) struct Paused(u64);

impl EffectTrace {
    pub(crate) fn resume(&mut self, call: Paused, virtual_tick: Option<u64>) -> Attempts<'_> {
        Attempts {
            trace: self,
            call: call.0,
            virtual_tick,
            last: None,
        }
    }
}

const _: () = assert!(MAX_PENDING * size_of::<Record>() <= MAX_DETAIL_BYTES_PER_SECOND);

/// Run a physical read and record its outcome. Providers that already retry
/// can call this once per attempt. It never initiates or authorizes a retry.
pub struct Attempts<'a> {
    trace: &'a mut EffectTrace,
    call: u64,
    virtual_tick: Option<u64>,
    last: Option<u64>,
}

impl Attempts<'_> {
    pub fn read<T>(
        &mut self,
        attempt: impl FnOnce() -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        self.run(attempt, Outcome::provider)
    }

    /// Observe one mutation attempt and its reported commit before any
    /// separate validation of the resulting state.
    pub fn mutation(
        &mut self,
        attempt: impl FnOnce() -> Result<(), ProviderError>,
    ) -> Result<(), ProviderError> {
        self.io(attempt, true)
    }

    pub(crate) fn io<T>(
        &mut self,
        attempt: impl FnOnce() -> Result<T, ProviderError>,
        commits: bool,
    ) -> Result<T, ProviderError> {
        let result = self.run(attempt, Outcome::provider);
        if commits && result.is_ok() {
            self.record(Kind::Committed {
                call: self.call,
                attempt: self.last,
            });
        }
        result
    }

    /// Observe one physical seed request, keeping the returned seed private.
    pub fn seed(
        &mut self,
        attempt: impl FnOnce() -> Result<Result<u64, RandomError>, crate::ExecutionFailure>,
    ) -> Result<Result<u64, RandomError>, crate::ExecutionFailure> {
        self.run(attempt, Outcome::seed)
    }

    pub(crate) fn allocated_read_result(&mut self) {
        self.record(Kind::AllocatedReadResult {
            call: self.call,
            attempt: self.last,
        });
    }

    fn run<T>(&mut self, attempt: impl FnOnce() -> T, outcome: impl FnOnce(&T) -> Outcome) -> T {
        let started = self.trace.clock(self.virtual_tick);
        let result = attempt();
        self.last = self.record(Kind::Attempt {
            call: self.call,
            retry_of: self.last,
            started,
            outcome: outcome(&result),
        });
        result
    }

    pub(crate) fn pause(self) -> Paused {
        Paused(self.call)
    }

    pub(crate) fn finish(mut self, outcome: Outcome) {
        self.record(Kind::Returned {
            call: self.call,
            outcome,
        });
    }

    fn record(&mut self, kind: Kind) -> Option<u64> {
        self.trace.record(self.trace.clock(self.virtual_tick), kind)
    }
}
