//! Compare authorized release profiles against a declared eligible population.
use super::{CapturePolicy, Classification, events::MAX_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GroupKey {
    pub workload: String,
    pub target: String,
    pub shape: String,
    pub precision: String,
    pub path: String,
    pub sampling: Sampling,
    pub clock: Clock,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Sampling {
    Census {},
    Sampled { rule: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockKind {
    HostMonotonic,
    Device,
    Virtual,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Clock {
    pub kind: ClockKind,
    pub domain: String,
    pub unit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WithheldGroups {
    Known { count: u64 },
    Unknown {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    release: String,
    controlled_protocol: Option<String>,
    withheld_groups: WithheldGroups,
    groups: Vec<ManifestGroup>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestGroup {
    key: GroupKey,
    eligible_inventory_complete: bool,
    calls: Vec<Call>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: u64,
    timing: Timing,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Timing {
    Complete { duration: u64 },
    Unsampled {},
    Lost {},
    Incomplete {},
    Withheld {},
    Unknown {},
}

struct Group {
    inventory_complete: bool,
    calls: BTreeMap<u64, Timing>,
}

/// A validated, authorized snapshot supplied by a timing harness.
pub struct Profile {
    release: String,
    controlled_protocol: Option<String>,
    withheld_groups: WithheldGroups,
    groups: BTreeMap<GroupKey, Group>,
}

impl Profile {
    /// Classify the entire manifest, including labels, IDs and the information
    /// controlling record presence, before calling. This grants no file access.
    pub fn read(
        bytes: &[u8],
        policy: CapturePolicy,
        metadata: Classification,
    ) -> Result<Self, &'static str> {
        policy.check_metadata(metadata)?;
        if bytes.len() > MAX_BYTES {
            return Err("release profile exceeds byte budget");
        }
        let manifest: Manifest =
            serde_json::from_slice(bytes).map_err(|_| "invalid release profile JSON")?;
        if manifest.version != 1 {
            return Err("unsupported release profile version");
        }
        check_label(&manifest.release)?;
        if let Some(protocol) = &manifest.controlled_protocol {
            check_label(protocol)?;
        }

        let mut groups = BTreeMap::new();
        for group in manifest.groups {
            group.key.validate()?;
            let mut calls = BTreeMap::new();
            for call in group.calls {
                if matches!(call.timing, Timing::Unsampled {})
                    && matches!(group.key.sampling, Sampling::Census {})
                {
                    return Err("census release profile contains an unsampled call");
                }
                if calls.insert(call.id, call.timing).is_some() {
                    return Err("duplicate eligible call ID in release profile group");
                }
            }
            let profile_group = Group {
                inventory_complete: group.eligible_inventory_complete,
                calls,
            };
            if groups.insert(group.key, profile_group).is_some() {
                return Err("duplicate release profile group");
            }
        }
        Ok(Self {
            release: manifest.release,
            controlled_protocol: manifest.controlled_protocol,
            withheld_groups: manifest.withheld_groups,
            groups,
        })
    }

    /// Pair only eligible IDs with the same workload, configuration, sampling
    /// rule and clock. Unmatched observations remain visible in side summaries.
    pub fn compare<'a>(&'a self, candidate: &'a Self) -> Comparison<'a> {
        let mut groups = BTreeMap::<_, (Option<&Group>, Option<&Group>)>::new();
        for (key, group) in &self.groups {
            groups.entry(key).or_default().0 = Some(group);
        }
        for (key, group) in &candidate.groups {
            groups.entry(key).or_default().1 = Some(group);
        }

        let groups: Vec<_> = groups
            .into_iter()
            .map(|(key, (baseline, candidate))| GroupComparison {
                key,
                baseline: baseline.map(Group::summary),
                candidate: candidate.map(Group::summary),
                matched: baseline
                    .zip(candidate)
                    .map(|(baseline, candidate)| baseline.matched(candidate)),
            })
            .collect();
        let controlled = self.controlled_protocol.is_some()
            && self.controlled_protocol == candidate.controlled_protocol
            && self.withheld_groups == (WithheldGroups::Known { count: 0 })
            && candidate.withheld_groups == (WithheldGroups::Known { count: 0 })
            && !groups.is_empty()
            && groups.iter().all(GroupComparison::fully_matched_census);
        Comparison {
            version: 1,
            attribution: if controlled {
                Attribution::ControlledRerunReported
            } else {
                Attribution::ControlledRerunRequired
            },
            baseline: self.release_summary(),
            candidate: candidate.release_summary(),
            groups,
        }
    }

    fn release_summary(&self) -> ReleaseSummary<'_> {
        ReleaseSummary {
            release: &self.release,
            controlled_protocol: self.controlled_protocol.as_deref(),
            withheld_groups: self.withheld_groups,
        }
    }
}

impl GroupKey {
    fn validate(&self) -> Result<(), &'static str> {
        for label in [
            &self.workload,
            &self.target,
            &self.shape,
            &self.precision,
            &self.path,
            &self.clock.domain,
            &self.clock.unit,
        ] {
            check_label(label)?;
        }
        if let Sampling::Sampled { rule } = &self.sampling {
            check_label(rule)?;
        }
        Ok(())
    }
}

fn check_label(label: &str) -> Result<(), &'static str> {
    if label.len() > 128 || label.trim().is_empty() || label.chars().any(char::is_control) {
        return Err("invalid release profile label");
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Comparison<'a> {
    pub version: u32,
    pub attribution: Attribution,
    pub baseline: ReleaseSummary<'a>,
    pub candidate: ReleaseSummary<'a>,
    pub groups: Vec<GroupComparison<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Attribution {
    ControlledRerunRequired,
    ControlledRerunReported,
}

#[derive(Debug, Serialize)]
pub struct ReleaseSummary<'a> {
    pub release: &'a str,
    pub controlled_protocol: Option<&'a str>,
    pub withheld_groups: WithheldGroups,
}

#[derive(Debug, Serialize)]
pub struct GroupComparison<'a> {
    pub key: &'a GroupKey,
    pub baseline: Option<Population>,
    pub candidate: Option<Population>,
    pub matched: Option<Matched>,
}

#[derive(Debug, Serialize)]
pub struct Population {
    /// Exact eligible total, if the inventory is complete.
    pub eligible: Option<usize>,
    pub known_eligible: usize,
    pub complete: usize,
    pub missing: Missing,
    pub quantiles: Quantiles,
}

#[derive(Debug, Default, Serialize)]
pub struct Missing {
    pub unsampled: usize,
    pub lost: usize,
    pub incomplete: usize,
    pub withheld: usize,
    pub unknown: usize,
}

#[derive(Debug, Serialize)]
pub struct Matched {
    /// Exact intersection size, if both inventories are complete.
    pub eligible: Option<usize>,
    pub known_eligible: usize,
    pub complete: usize,
    pub missing: usize,
    pub baseline_quantiles: Quantiles,
    pub candidate_quantiles: Quantiles,
}

#[derive(Debug, Serialize)]
pub struct Quantiles {
    pub p50: Option<u64>,
    pub p95: Option<u64>,
    pub p99: Option<u64>,
}

impl Group {
    fn summary(&self) -> Population {
        let mut durations = Vec::new();
        let mut missing = Missing::default();
        for timing in self.calls.values() {
            match timing {
                Timing::Complete { duration } => durations.push(*duration),
                Timing::Unsampled {} => missing.unsampled += 1,
                Timing::Lost {} => missing.lost += 1,
                Timing::Incomplete {} => missing.incomplete += 1,
                Timing::Withheld {} => missing.withheld += 1,
                Timing::Unknown {} => missing.unknown += 1,
            }
        }
        Population {
            eligible: self.inventory_complete.then_some(self.calls.len()),
            known_eligible: self.calls.len(),
            complete: durations.len(),
            missing,
            quantiles: Quantiles::new(durations),
        }
    }

    fn matched(&self, candidate: &Self) -> Matched {
        let mut known_eligible = 0;
        let mut baseline_durations = Vec::new();
        let mut candidate_durations = Vec::new();
        for (id, baseline_timing) in &self.calls {
            let Some(candidate_timing) = candidate.calls.get(id) else {
                continue;
            };
            known_eligible += 1;
            if let (
                Timing::Complete { duration: baseline },
                Timing::Complete {
                    duration: candidate,
                },
            ) = (baseline_timing, candidate_timing)
            {
                baseline_durations.push(*baseline);
                candidate_durations.push(*candidate);
            }
        }
        let complete = baseline_durations.len();
        Matched {
            eligible: (self.inventory_complete && candidate.inventory_complete)
                .then_some(known_eligible),
            known_eligible,
            complete,
            missing: known_eligible - complete,
            baseline_quantiles: Quantiles::new(baseline_durations),
            candidate_quantiles: Quantiles::new(candidate_durations),
        }
    }
}

impl GroupComparison<'_> {
    fn fully_matched_census(&self) -> bool {
        let (Some(baseline), Some(candidate), Some(matched)) =
            (&self.baseline, &self.candidate, &self.matched)
        else {
            return false;
        };
        matches!(self.key.sampling, Sampling::Census {})
            && matched.complete > 0
            && baseline.eligible == Some(matched.complete)
            && candidate.eligible == Some(matched.complete)
    }
}

impl Quantiles {
    fn new(mut durations: Vec<u64>) -> Self {
        durations.sort_unstable();
        let percentile = |percent: usize, min_count| {
            let count = durations.len();
            (count >= min_count).then(|| durations[(count * percent).div_ceil(100) - 1])
        };
        Self {
            p50: percentile(50, 1),
            p95: percentile(95, 1),
            p99: percentile(99, 10_000),
        }
    }
}
