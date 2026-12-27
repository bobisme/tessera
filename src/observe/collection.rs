//! Bounded, opt-in metadata collection from the checked integer interpreter.
use super::{
    CapturePolicy, Classification, Dictionary, Mode, Progress,
    events::{Count, metadata_outcome},
};
use crate::{ExecutionFailure, Graph, RunOutput, Value};
use serde::Serialize;
use std::{collections::VecDeque, mem::size_of, num::NonZeroU64, time::Instant};

pub const MAX_KEYS: usize = 4_096;
pub const MAX_RESERVED_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_FLIGHT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_DETAIL_RECORDS_PER_SECOND: usize = 10_000;
pub const MAX_DETAIL_BYTES_PER_SECOND: usize = 1024 * 1024;

#[derive(Clone, Copy)]
pub struct Sample {
    /// Include invocation 1 and every `every` invocations thereafter.
    pub every: NonZeroU64,
    pub capacity: usize,
}

impl Sample {
    pub fn one_percent(capacity: usize) -> Self {
        Self {
            every: NonZeroU64::new(100).unwrap(),
            capacity,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Detail<'a> {
    /// Selected physical work IDs. Use zero to include input admission.
    /// Detailed capture also includes invocation termination.
    pub work: &'a [usize],
    pub capacity: usize,
    pub records_per_second: usize,
    pub bytes_per_second: usize,
}

impl<'a> Detail<'a> {
    pub fn new(work: &'a [usize], capacity: usize) -> Self {
        Self {
            work,
            capacity,
            records_per_second: MAX_DETAIL_RECORDS_PER_SECOND,
            bytes_per_second: MAX_DETAIL_BYTES_PER_SECOND,
        }
    }
}

#[derive(Default)]
pub struct Options<'a> {
    pub aggregate: bool,
    pub sampled: Option<Sample>,
    pub detailed: Option<Detail<'a>>,
    pub flight_bytes: Option<usize>,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameKind {
    Admission,
    Attempt,
    Termination,
}

/// One complete, fixed-width metadata record. It has no payload fields, links
/// or heap allocations. `FRAME_BYTES` is its in-memory budget charge, not
/// the byte length of an export.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Frame {
    pub invocation: u64,
    /// Starts at 1 for each invocation, before applying channel filters.
    pub ordinal: u64,
    pub work: u32,
    /// An integer metadata result from [`super::events::code::outcome`].
    pub outcome: u32,
    pub kind: FrameKind,
}

pub const FRAME_BYTES: usize = size_of::<Frame>();
const _: () = assert!(FRAME_BYTES <= 64 * 1024);

#[derive(Clone, Copy, Debug)]
pub enum Channel {
    Sampled,
    Detailed,
}

#[derive(Debug, Default, Serialize)]
pub struct ChannelHealth {
    pub capacity_dropped: Count,
    pub rate_dropped: Count,
    /// Inclusive first and last affected one-second windows since collection
    /// opened. Intermediate windows need not all have loss.
    pub rate_loss_windows: Option<(u64, u64)>,
    pub undelivered_at_sink_failure: Count,
    pub stopped_invocations: Count,
}

#[derive(Debug, Default, Serialize)]
pub struct Health {
    pub invocations: Count,
    pub failed_invocations: Count,
    pub unsampled_invocations: Count,
    pub sampled_invocations: Count,
    pub sampled: ChannelHealth,
    pub detailed: ChannelHealth,
    pub flight_evicted: Count,
    pub flight_frozen: bool,
    pub sink_dead: bool,
    /// Invocations without a representable ID after the ID counter saturated.
    pub unidentifiable_invocations: Count,
}

#[derive(Debug, Default, Serialize)]
pub struct WorkCounts {
    pub completed: Count,
    pub failed: Count,
}

struct Site {
    work: usize,
    detailed: bool,
    counts: WorkCounts,
}

struct Buffer {
    frames: VecDeque<Frame>,
    limit: usize,
}

impl Buffer {
    fn new(limit: usize) -> Result<Self, &'static str> {
        let mut frames = VecDeque::new();
        frames
            .try_reserve_exact(limit)
            .map_err(|_| "observation buffer unavailable")?;
        Ok(Self { frames, limit })
    }

    fn offer(&mut self, frame: Frame, health: &mut ChannelHealth) {
        if self.frames.len() == self.limit {
            health.capacity_dropped.add(1);
        } else {
            self.frames.push_back(frame);
        }
    }
}

struct Rate {
    start: Instant,
    window: u64,
    offered: usize,
    limit: usize,
}

impl Rate {
    fn admit(&mut self, elapsed_seconds: u64, health: &mut ChannelHealth) -> bool {
        if self.window != elapsed_seconds {
            self.window = elapsed_seconds;
            self.offered = 0;
        }
        if self.offered == self.limit {
            health.rate_dropped.add(1);
            let windows = health
                .rate_loss_windows
                .get_or_insert((self.window, self.window));
            windows.1 = self.window;
            return false;
        }
        self.offered += 1;
        true
    }
}

/// One collection run over repeated invocations of a bound graph and mode.
/// Buffers never call a sink. The owner can inspect or deliver frames between
/// invocations, and signal a failed sink through the independent health path.
pub struct Collection<'g> {
    graph: &'g Graph,
    mode: Mode,
    dictionary: Option<Dictionary>,
    aggregate: bool,
    sites: Vec<Site>,
    rule: Option<Sample>,
    until_sample: u64,
    sampled: Option<Buffer>,
    detailed: Option<(Buffer, Rate)>,
    flight: Option<Buffer>,
    health: Health,
}

impl<'g> Collection<'g> {
    /// The classification covers the entire view, including counts, selection,
    /// loss and termination. No enabled channel may bypass authorization.
    pub fn new(
        graph: &'g Graph,
        mode: Mode,
        policy: CapturePolicy,
        classification: Classification,
        options: Options<'_>,
    ) -> Result<Self, String> {
        let Options {
            aggregate,
            sampled,
            detailed,
            flight_bytes,
        } = options;
        let mut session = Self {
            graph,
            mode,
            dictionary: None,
            aggregate,
            sites: Vec::new(),
            rule: sampled,
            until_sample: 0,
            sampled: None,
            detailed: None,
            flight: None,
            health: Health::default(),
        };
        if !aggregate && sampled.is_none() && detailed.is_none() && flight_bytes.is_none() {
            return Ok(session);
        }
        policy.check_metadata(classification)?;
        let keys = graph.nodes.len() + graph.contracts.len() + 1;
        if aggregate && keys > MAX_KEYS {
            return Err("aggregate work inventory exceeds 4096 static keys".into());
        }
        if detailed.is_some_and(|detail| {
            detail.work.len() > keys
                || detail.records_per_second > MAX_DETAIL_RECORDS_PER_SECOND
                || detail.bytes_per_second > MAX_DETAIL_BYTES_PER_SECOND
        }) {
            return Err("detailed collection exceeds limits".into());
        }
        if flight_bytes.is_some_and(|bytes| !(FRAME_BYTES..=MAX_FLIGHT_BYTES).contains(&bytes)) {
            return Err("invalid flight recorder byte limit".into());
        }
        let flight_frames = flight_bytes.map_or(0, |bytes| bytes / FRAME_BYTES);
        let detailed_frames = detailed.map_or(0, |detail| detail.capacity);
        let sampled_frames = sampled.map_or(0, |sample| sample.capacity);
        let total_frames = flight_frames
            .saturating_add(detailed_frames)
            .saturating_add(sampled_frames);
        let mut reservation = inventory_reservation(graph).saturating_add(size_of::<Self>());
        if aggregate || detailed.is_some() {
            reservation = reservation.saturating_add(keys.saturating_mul(size_of::<Site>()));
        }
        if reservation.saturating_add(total_frames.saturating_mul(FRAME_BYTES)) > MAX_RESERVED_BYTES
        {
            return Err("observation reservations exceed 8 MiB".into());
        }

        let dictionary = graph.execution_dictionary(mode)?;
        if aggregate || detailed.is_some() {
            session
                .sites
                .try_reserve_exact(keys)
                .map_err(|_| "observation inventory unavailable")?;
            let selected = dictionary.work.iter().filter(|work| work.selected);
            for work in std::iter::once(0).chain(selected.map(|work| work.id)) {
                session.sites.push(Site {
                    work,
                    detailed: false,
                    counts: WorkCounts::default(),
                });
            }
        }
        if dictionary
            .work
            .last()
            .is_some_and(|work| u32::try_from(work.id).is_err())
        {
            return Err("observation work ID overflow".into());
        }
        if let Some(detail) = detailed {
            for &work in detail.work {
                let site = session
                    .site(work)
                    .ok_or("detailed selector is outside the selected work inventory")?;
                if site.detailed {
                    return Err("duplicate detailed selector".into());
                }
                site.detailed = true;
            }
            session.detailed = Some((
                Buffer::new(detailed_frames)?,
                Rate {
                    start: Instant::now(),
                    window: 0,
                    offered: 0,
                    limit: detail
                        .records_per_second
                        .min(detail.bytes_per_second / FRAME_BYTES),
                },
            ));
        }
        if sampled.is_some() {
            session.sampled = Some(Buffer::new(sampled_frames)?);
        }
        if flight_bytes.is_some() {
            session.flight = Some(Buffer::new(flight_frames)?);
        }
        session.dictionary = Some(dictionary);
        Ok(session)
    }

    pub fn dictionary(&self) -> Option<&Dictionary> {
        self.dictionary.as_ref()
    }

    pub fn health(&self) -> &Health {
        &self.health
    }

    pub fn sampling_rule(&self) -> Option<Sample> {
        self.rule
    }

    pub fn counters(&self) -> impl Iterator<Item = (usize, &WorkCounts)> {
        self.sites
            .iter()
            .filter(|_| self.aggregate)
            .map(|site| (site.work, &site.counts))
    }

    fn buffer(&mut self, channel: Channel) -> Option<&mut Buffer> {
        match channel {
            Channel::Sampled => self.sampled.as_mut(),
            Channel::Detailed => self.detailed.as_mut().map(|(buffer, _)| buffer),
        }
    }

    pub fn pending(&self, channel: Channel) -> impl Iterator<Item = &Frame> {
        let buffer = match channel {
            Channel::Sampled => self.sampled.as_ref(),
            Channel::Detailed => self.detailed.as_ref().map(|(buffer, _)| buffer),
        };
        buffer.into_iter().flat_map(|buffer| &buffer.frames)
    }

    /// Remove exactly the oldest frames after the sink has accepted them.
    pub fn acknowledge(&mut self, channel: Channel, count: usize) -> Result<(), &'static str> {
        let buffer = self.buffer(channel).ok_or("observation channel disabled")?;
        if count > buffer.frames.len() {
            return Err("cannot acknowledge frames outside pending buffer");
        }
        buffer.frames.drain(..count);
        Ok(())
    }

    /// Permanently stop the sink-facing channels and charge their outstanding
    /// records. Local counters and the flight recorder need no external sink.
    pub fn sink_failed(&mut self) {
        self.health.sink_dead = true;
        if let Some(buffer) = self.sampled.as_mut() {
            self.health
                .sampled
                .undelivered_at_sink_failure
                .add(buffer.frames.len() as u64);
            buffer.frames.clear();
        }
        if let Some((buffer, _)) = self.detailed.as_mut() {
            self.health
                .detailed
                .undelivered_at_sink_failure
                .add(buffer.frames.len() as u64);
            buffer.frames.clear();
        }
    }

    pub fn flight_frames(&self) -> impl Iterator<Item = &Frame> {
        self.flight.iter().flat_map(|buffer| &buffer.frames)
    }

    pub fn run_with<T>(
        &mut self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> Result<RunOutput<T>, ExecutionFailure> {
        let graph = self.graph;
        let optimize = self.mode == Mode::Optimized;
        if self.dictionary.is_none() {
            return graph
                .execute_checked(input, optimize)
                .map(|values| RunOutput {
                    trace: Vec::new(),
                    fields: graph.encode_fields(&values, encode),
                });
        }

        self.health.invocations.add(1);
        let invocation = self.health.invocations.value;
        let identified = !self.health.invocations.overflow;
        if !identified {
            self.health.unidentifiable_invocations.add(1);
        }
        let sampled = self.select_sample();
        let detailed = self.detailed.is_some();
        if self.health.sink_dead && sampled {
            self.health.sampled.stopped_invocations.add(1);
        }
        if self.health.sink_dead && detailed {
            self.health.detailed.stopped_invocations.add(1);
        }
        let sample = identified && !self.health.sink_dead && sampled;
        let detail = identified && !self.health.sink_dead && detailed;
        let flight = identified && self.flight.is_some() && !self.health.flight_frozen;
        let mut ordinal = 0;
        let values = if self.aggregate || sample || detail || flight {
            graph.execute_recording(input, optimize, |work, progress| {
                let Progress::Finished(failure) = progress else {
                    return;
                };
                let detail = self.count(work, failure.is_some()) && detail;
                ordinal += 1;
                if sample || detail || flight {
                    self.offer(
                        Frame {
                            invocation,
                            ordinal,
                            work: work as u32,
                            outcome: metadata_outcome(failure),
                            kind: if work == 0 {
                                FrameKind::Admission
                            } else {
                                FrameKind::Attempt
                            },
                        },
                        sample,
                        detail,
                        flight,
                    );
                }
            })
        } else {
            graph.execute_checked(input, optimize)
        };
        let failure = values.as_ref().err().map(|failure| failure.class);
        if failure.is_some() {
            self.health.failed_invocations.add(1);
        }
        if sample || detail || flight {
            self.offer(
                Frame {
                    invocation,
                    ordinal: ordinal + 1,
                    work: 0,
                    outcome: metadata_outcome(failure),
                    kind: FrameKind::Termination,
                },
                sample,
                detail,
                flight,
            );
        }
        self.health.flight_frozen |= failure.is_some() && self.flight.is_some();
        values.map(|values| RunOutput {
            trace: Vec::new(),
            fields: graph.encode_fields(&values, encode),
        })
    }

    fn select_sample(&mut self) -> bool {
        let Some(rule) = self.rule else {
            return false;
        };
        if self.until_sample == 0 {
            self.until_sample = rule.every.get() - 1;
            self.health.sampled_invocations.add(1);
            true
        } else {
            self.until_sample -= 1;
            self.health.unsampled_invocations.add(1);
            false
        }
    }

    fn site(&mut self, work: usize) -> Option<&mut Site> {
        let index = self
            .sites
            .binary_search_by_key(&work, |site| site.work)
            .ok()?;
        Some(&mut self.sites[index])
    }

    fn count(&mut self, work: usize, failed: bool) -> bool {
        let aggregate = self.aggregate;
        let Some(site) = self.site(work) else {
            return false;
        };
        if aggregate {
            site.counts.completed.add(1);
            site.counts.failed.add(u64::from(failed));
        }
        site.detailed
    }

    fn offer(&mut self, frame: Frame, sample: bool, detail: bool, flight: bool) {
        if sample && let Some(buffer) = &mut self.sampled {
            buffer.offer(frame, &mut self.health.sampled);
        }
        if detail && let Some((buffer, rate)) = &mut self.detailed {
            let elapsed = rate.start.elapsed().as_secs();
            if rate.admit(elapsed, &mut self.health.detailed) {
                buffer.offer(frame, &mut self.health.detailed);
            }
        }
        if flight && let Some(buffer) = &mut self.flight {
            if buffer.frames.len() == buffer.limit {
                buffer.frames.pop_front();
                self.health.flight_evicted.add(1);
            }
            buffer.frames.push_back(frame);
        }
    }
}

// Reserve conservatively before the dictionary builder allocates. Each graph
// row covers spare Vec capacity and subordinate fixed-size metadata (up to two
// work alternatives, each with one operation; inputs have at most two slots).
// A fixed allowance covers the dictionary identity and empty inventory.
fn inventory_reservation(graph: &Graph) -> usize {
    let calls = graph
        .observation_origins
        .as_ref()
        .map_or(0, |o| o.calls.len());
    let rows = graph.nodes.len()
        + graph.contracts.len()
        + graph.helper_contracts.len()
        + graph.outputs.len()
        + calls;
    4_096usize.saturating_add(rows.saturating_mul(1_024))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::Grant;

    #[test]
    fn detail_renews_its_record_budget_and_marks_affected_windows() {
        let mut rate = Rate {
            start: Instant::now(),
            window: 0,
            offered: 0,
            limit: 1,
        };
        let mut health = ChannelHealth::default();
        assert!(rate.admit(0, &mut health));
        assert!(!rate.admit(0, &mut health));
        assert!(rate.admit(1, &mut health));
        assert!(rate.admit(4, &mut health));
        assert!(!rate.admit(4, &mut health));
        assert_eq!(health.rate_dropped.value, 2);
        assert_eq!(health.rate_loss_windows, Some((0, 4)));
    }

    #[test]
    fn overflow_preserves_counts_and_never_reuses_invocation_ids() {
        let graph = crate::parse("f(xs) ← sum(xs)").unwrap();
        let g = Grant::Metadata;
        let mut collection = Collection::new(
            &graph,
            Mode::Optimized,
            CapturePolicy::new(g, g, g, g),
            Classification::Public,
            Options {
                aggregate: true,
                flight_bytes: Some(FRAME_BYTES * 4),
                ..Options::default()
            },
        )
        .unwrap();
        collection.health.invocations.value = u64::MAX - 1;
        collection.sites[0].counts.completed.value = u64::MAX;
        assert!(collection.run_with(vec![1], ToString::to_string).is_ok());
        assert!(collection.run_with(vec![2], ToString::to_string).is_ok());
        assert!(
            collection
                .flight_frames()
                .all(|frame| frame.invocation == u64::MAX)
        );
        assert_eq!(collection.flight_frames().count(), 3);
        assert_eq!(collection.health.unidentifiable_invocations.value, 1);
        assert!(collection.health.invocations.overflow);
        let (_, counts) = collection.counters().next().unwrap();
        assert_eq!(counts.completed.value, u64::MAX);
        assert!(counts.completed.overflow);
    }
}
