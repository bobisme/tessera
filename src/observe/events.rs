//! Offline event evidence. A successfully decoded prefix need not be a complete run.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod artifact;
mod capture;
mod wire;
pub use artifact::{TraceReport, check_trace, write_trace};
pub(super) use artifact::{read_trace, trace_report};
pub(super) use capture::metadata_outcome;
pub use capture::{MetadataCapture, MetadataRecorder, OperationOutcome, Recording};
pub use wire::{MAX_BYTES, decode, encode};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub major: u16,
    pub minor: u16,
    pub dictionary: String,
    pub run: String,
    pub channels: BTreeSet<String>,
    pub filters: Vec<String>,
    pub permitted_fields: BTreeSet<String>,
    pub required_features: Vec<String>,
    /// Producer to clock domain. Streams may share a clock.
    pub producers: BTreeMap<u32, u32>,
    pub clocks: BTreeMap<u32, Clock>,
    /// Physical work to logical operations; empty for contract checks.
    pub work: BTreeMap<u32, Vec<u32>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    pub kind: Domain,
    pub unit: String,
    pub epoch: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    /// The fixed-width tick field is zero; no clock was sampled.
    Untimed,
    Monotonic,
    Device,
    Virtual,
    Wall,
}

impl Header {
    fn check_tick(&self, event: &Event) -> Result<(), &'static str> {
        if event.tick != 0
            && self
                .clocks
                .get(&event.clock)
                .is_some_and(|c| c.kind == Domain::Untimed)
        {
            return Err("untimed event has a tick");
        }
        Ok(())
    }

    /// Check a separately supplied build dictionary before joining source evidence.
    pub fn check_dictionary(&self, dictionary: &super::Dictionary) -> Result<(), &'static str> {
        self.check()?;
        if dictionary.version != super::DICTIONARY_VERSION
            || self.dictionary != dictionary.id
            || self.work.len() != dictionary.work.len()
        {
            return Err("event dictionary mismatch");
        }
        let mut seen = BTreeSet::new();
        for work in &dictionary.work {
            let id = u32::try_from(work.id).map_err(|_| "work ID overflow")?;
            if !seen.insert(id)
                || self.work.get(&id).is_none_or(|ops| {
                    ops.iter()
                        .map(|&op| op as usize)
                        .ne(work.operations.iter().copied())
                })
            {
                return Err("event work inventory mismatch");
            }
        }
        Ok(())
    }

    fn check(&self) -> Result<(), &'static str> {
        if self.major != 1 {
            return Err("unsupported event schema major");
        }
        if self.run.is_empty()
            || self.dictionary.is_empty()
            || self.channels.is_empty()
            || self.producers.is_empty()
            || self.producers.contains_key(&0)
            || self.clocks.contains_key(&0)
            || self
                .producers
                .values()
                .any(|id| !self.clocks.contains_key(id))
            || self.clocks.values().any(|c| {
                c.unit.is_empty()
                    || (c.kind == Domain::Virtual && c.epoch.as_ref().is_none_or(String::is_empty))
                    || (c.kind == Domain::Untimed && (c.unit != "none" || c.epoch.is_some()))
            })
            || self.work.contains_key(&0)
            || self.work.values().flatten().any(|&id| id == 0)
        {
            return Err("invalid event header");
        }
        Ok(())
    }
}

/// Stable v1 codes. Unknown codes survive decoding but cannot support conclusions.
pub mod code {
    pub mod kind {
        pub const BEGIN: u32 = 1;
        pub const END: u32 = 2;
        pub const USE: u32 = 3;
        pub const ATTEMPT: u32 = 4;
        pub const ENQUEUE: u32 = 5;
        pub const RESULT: u32 = 6;
        /// Aggregate checked integer input admission (no work or invocation).
        pub const ADMISSION: u32 = 7;
    }
    pub mod role {
        pub const BEGIN: u32 = 1;
        pub const VALUE: u32 = 2;
        pub const RETRY: u32 = 3;
        pub const LAUNCH: u32 = 4;
        pub const PARENT: u32 = 5;
        pub const FINAL: u32 = 6;
    }
    pub mod outcome {
        pub const PENDING: u32 = 1;
        pub const OK: u32 = 2;
        pub const FAILED: u32 = 3;
        pub const TIMEOUT: u32 = 4;
        pub const ACCEPTED: u32 = 5;
        pub const ARITHMETIC: u32 = 6;
        pub const BOUNDS: u32 = 7;
        pub const PREDICATE_EVALUATION: u32 = 8;
        pub const PRECONDITION: u32 = 9;
        pub const POSTCONDITION: u32 = 10;
        pub const UNKNOWN_FAILURE: u32 = 11;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Id {
    pub producer: u32,
    #[serde(with = "decimal")]
    pub sequence: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    #[serde(flatten)]
    pub id: Id,
    pub kind: u32,
    pub invocation: u32,
    pub work: u32,
    pub attempt: u32,
    pub clock: u32,
    #[serde(with = "decimal")]
    pub tick: u64,
    pub links: Vec<(u32, Id)>,
    pub outcome: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trailer {
    pub sequences: BTreeMap<u32, Count>,
    pub loss: BTreeMap<String, Count>,
    pub collection_complete: bool,
    pub application: Application,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Application {
    Ok,
    Failed,
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Count {
    #[serde(with = "decimal")]
    pub value: u64,
    pub overflow: bool,
}

impl Count {
    pub fn add(&mut self, n: u64) {
        if let Some(sum) = self.value.checked_add(n) {
            self.value = sum;
        } else {
            self.value = u64::MAX;
            self.overflow = true;
        }
    }
}

mod decimal {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(n: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(n)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        if text.starts_with('+') || (text.len() > 1 && text.starts_with('0')) {
            return Err(D::Error::custom("noncanonical counter"));
        }
        text.parse().map_err(D::Error::custom)
    }
}

#[derive(Debug)]
pub struct Run {
    pub header: Header,
    pub events: Vec<Event>,
    pub trailer: Option<Trailer>,
    pub truncated: bool,
    pub unknown_required: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub complete: bool,
    pub application: Option<Application>,
    pub issues: BTreeSet<&'static str>,
    pub gaps: Count,
    pub unfinished: Vec<Id>,
    pub orphans: Vec<Id>,
    pub attempts: Count,
    pub consumers: Count,
    pub results: Count,
    pub spans: Vec<Span>,
    pub clocks: BTreeMap<u32, Intervals>,
}

#[derive(Debug, Serialize)]
pub struct Span {
    pub begin: Id,
    pub end: Id,
    pub clock: u32,
    #[serde(with = "decimal")]
    pub duration: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Intervals {
    pub busy: Count,
    /// Time covered by at least two spans, counted once even for three or more.
    pub overlap: Count,
}

use code::{kind as k, outcome as o, role as r};

fn failed(outcome: u32) -> bool {
    matches!(
        outcome,
        o::FAILED
            | o::TIMEOUT
            | o::ARITHMETIC
            | o::BOUNDS
            | o::PREDICATE_EVALUATION
            | o::PRECONDITION
            | o::POSTCONDITION
            | o::UNKNOWN_FAILURE
    )
}

fn compatible(event: &Event, role: u32, prior: &Event) -> bool {
    let same = event.invocation == prior.invocation && event.work == prior.work;
    match role {
        r::BEGIN => {
            matches!(event.kind, k::END | k::ATTEMPT)
                && prior.kind == k::BEGIN
                && same
                && prior.attempt == event.attempt
        }
        r::VALUE => matches!(prior.kind, k::END | k::RESULT) && prior.outcome == o::OK,
        r::RETRY => {
            prior.kind == k::ATTEMPT
                && event.kind == k::ATTEMPT
                && same
                && failed(prior.outcome)
                && prior.attempt.checked_add(1) == Some(event.attempt)
        }
        r::LAUNCH => {
            event.kind == k::BEGIN
                && prior.kind == k::ENQUEUE
                && prior.outcome == o::ACCEPTED
                && same
                && prior.attempt == event.attempt
        }
        r::PARENT => event.kind == k::BEGIN && prior.kind == k::BEGIN,
        r::FINAL => event.kind == k::RESULT && same && matches!(prior.kind, k::ATTEMPT | k::END),
        _ => false,
    }
}

impl Run {
    pub fn validate(&self) -> Result<Report, &'static str> {
        self.validate_with_links(|_, _, _| {})
    }

    /// Visit structurally compatible links during validation. Callers must
    /// discard the visited edges if validation fails (e.g. on a causal cycle).
    pub(super) fn validate_with_links(
        &self,
        mut link: impl FnMut(Id, u32, Id),
    ) -> Result<Report, &'static str> {
        let h = &self.header;
        h.check()?;
        let mut report = Report::default();
        let issues = &mut report.issues;
        if self.truncated {
            issues.insert("truncated frame");
        }
        if self.unknown_required || !h.required_features.is_empty() {
            issues.insert("unknown required feature");
        }
        let mut indices = BTreeMap::new();
        let mut last = BTreeMap::<u32, Id>::new();
        let mut edges = vec![vec![]; self.events.len()];
        let mut degree = vec![0usize; self.events.len()];
        let mut connect = |from: usize, to: usize| {
            edges[from].push(to);
            degree[to] += 1;
        };
        let mut open = BTreeSet::new();
        let mut attempts = BTreeSet::new();
        let mut results = BTreeSet::new();
        let mut invocations = BTreeMap::new();
        let mut admission = None;
        for (i, e) in self.events.iter().enumerate() {
            let id = e.id;
            if id.sequence == 0 || indices.insert(id, i).is_some() {
                return Err("invalid or duplicate event ID");
            }
            if h.producers.get(&id.producer) != Some(&e.clock) {
                return Err("event outside header inventory");
            }
            h.check_tick(e)?;
            if e.kind == k::ADMISSION {
                if admission.is_some()
                    || e.work != 0
                    || e.invocation != 0
                    || e.attempt != 0
                    || !e.links.is_empty()
                {
                    return Err("invalid admission event");
                }
                admission = Some(e.outcome);
                if h.minor < 2 {
                    issues.insert("admission requires event schema 1.2");
                }
            } else {
                if !h.work.contains_key(&e.work) || e.invocation == 0 {
                    return Err("event outside header inventory");
                }
                if invocations
                    .insert(e.invocation, e.work)
                    .is_some_and(|work| work != e.work)
                {
                    return Err("invocation changed work");
                }
            }
            let mut previous = 0;
            if let Some(prev) = last.insert(id.producer, id) {
                previous = prev.sequence;
                if previous >= id.sequence {
                    return Err("producer sequence regressed");
                }
                if h.clocks[&e.clock].kind != Domain::Wall
                    && self.events[indices[&prev]].tick > e.tick
                {
                    return Err("producer clock regressed");
                }
                connect(indices[&prev], i);
            }
            report.gaps.add(id.sequence - previous - 1);
            let terminal = e.outcome == o::OK || failed(e.outcome);
            let valid = match e.kind {
                k::BEGIN => {
                    open.insert(id);
                    e.outcome == o::PENDING
                }
                k::END => terminal,
                k::USE => {
                    report.consumers.add(1);
                    terminal
                }
                k::ATTEMPT => {
                    if !attempts.insert((e.invocation, e.attempt)) {
                        return Err("duplicate attempt");
                    }
                    report.attempts.add(1);
                    e.attempt != 0 && terminal
                }
                k::ENQUEUE => matches!(e.outcome, o::ACCEPTED | o::FAILED),
                k::RESULT => {
                    if !results.insert(e.invocation) {
                        return Err("duplicate logical result");
                    }
                    report.results.add(1);
                    terminal
                }
                k::ADMISSION => terminal,
                _ => {
                    issues.insert("unknown event kind");
                    false
                }
            };
            if !valid {
                issues.insert("unknown or incompatible outcome");
            }
        }
        let mut intervals = BTreeMap::<u32, Vec<(u64, bool)>>::new();
        for (i, e) in self.events.iter().enumerate() {
            let mut seen = BTreeSet::new();
            let mut roles = BTreeSet::new();
            for &(role, id) in &e.links {
                if !seen.insert((role, id)) || (!roles.insert(role) && role != r::VALUE) {
                    return Err("duplicate causal link");
                }
                let Some(&j) = indices.get(&id) else {
                    issues.insert("missing causal endpoint");
                    report.orphans.push(e.id);
                    continue;
                };
                connect(j, i);
                let prior = &self.events[j];
                if prior.clock == e.clock
                    && h.clocks[&e.clock].kind != Domain::Wall
                    && prior.tick > e.tick
                {
                    issues.insert("causal clock regression");
                }
                if !compatible(e, role, prior) {
                    issues.insert("incompatible causal endpoint");
                    continue;
                }
                link(e.id, role, id);
                if role == r::BEGIN {
                    if !open.remove(&id) {
                        return Err("span closed twice");
                    }
                    if prior.clock != e.clock || h.clocks[&e.clock].kind == Domain::Wall {
                        issues.insert("incomparable clock domains");
                        continue;
                    }
                    if h.clocks[&e.clock].kind == Domain::Untimed {
                        continue;
                    }
                    let duration = e.tick.checked_sub(prior.tick).ok_or("negative duration")?;
                    report.spans.push(Span {
                        begin: id,
                        end: e.id,
                        clock: e.clock,
                        duration,
                    });
                    intervals
                        .entry(e.clock)
                        .or_default()
                        .extend([(prior.tick, true), (e.tick, false)]);
                }
            }
            if (e.kind == k::END && !roles.contains(&r::BEGIN))
                || (e.kind == k::USE && !roles.contains(&r::VALUE))
                || (e.kind == k::ATTEMPT && e.attempt > 1 && !roles.contains(&r::RETRY))
            {
                issues.insert("missing required link");
            }
        }
        let mut ready: Vec<_> = degree
            .iter()
            .enumerate()
            .filter_map(|(i, &n)| (n == 0).then_some(i))
            .collect();
        let mut visited = 0;
        while let Some(i) = ready.pop() {
            visited += 1;
            for &next in &edges[i] {
                degree[next] -= 1;
                if degree[next] == 0 {
                    ready.push(next);
                }
            }
        }
        if visited != self.events.len() {
            return Err("causal cycle");
        }
        for (clock, mut points) in intervals {
            points.sort_unstable_by_key(|&(tick, start)| (tick, !start));
            let mut totals = Intervals::default();
            let mut active = 0usize;
            let mut prev = 0;
            for (tick, start) in points {
                if active > 0 {
                    totals.busy.add(tick - prev);
                }
                if active > 1 {
                    totals.overlap.add(tick - prev);
                }
                if start {
                    active += 1;
                } else {
                    active -= 1;
                }
                prev = tick;
            }
            report.clocks.insert(clock, totals);
        }
        report.unfinished = open.into_iter().collect();
        if !report.unfinished.is_empty() {
            issues.insert("unfinished spans");
        }
        if let Some(t) = &self.trailer {
            report.application = Some(t.application);
            if admission.is_some_and(failed) && matches!(t.application, Application::Ok) {
                issues.insert("successful application after rejected admission");
            }
            if !t.collection_complete {
                issues.insert("collection incomplete");
            }
            if t.sequences.keys().ne(h.producers.keys()) || t.loss.keys().ne(h.channels.iter()) {
                issues.insert("incomplete trailer inventory");
            }
            for (&producer, count) in &t.sequences {
                let observed = last.get(&producer).map_or(0, |id| id.sequence);
                report.gaps.add(
                    count
                        .value
                        .checked_sub(observed)
                        .ok_or("trailer sequence regressed")?,
                );
            }
            if t.loss.values().any(|c| c.value != 0) {
                issues.insert("channel loss");
            }
            if t.loss
                .values()
                .chain(t.sequences.values())
                .any(|c| c.overflow)
            {
                issues.insert("counter overflow");
            }
        } else {
            issues.insert("missing trailer");
        }
        if report.gaps.value > 0 {
            issues.insert("sequence gaps");
        }
        report.complete = issues.is_empty();
        Ok(report)
    }
}
