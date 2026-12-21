//! Claims are independent of source locations, graph numbering and prover syntax.
//! A site must be rediscovered on every graph, even when its claim is reusable.

use crate::{Graph, Library, Op, contract::Predicate};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::{Duration, Instant};
mod certificate;
mod composition;
mod dependencies;
pub mod search;
pub use composition::Composition;
pub use dependencies::Application;
pub(crate) use dependencies::proof_digest;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Ranking {
    pub descending: bool,
    pub k: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum VectorOp {
    Sort,
    Reverse,
    Positive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Claim {
    ProjectedFrequency {
        descending: bool,
        most: bool,
    },
    ProjectedSort {
        filtered: bool,
        reverse: bool,
    },
    SharedFrequency,
    FrequencyContract {
        descending: bool,
        most: bool,
    },
    Composed(Composition),
    /// The body switches and promised directions are encoded independently.
    /// The quota is universally quantified, never part of this receipt key.
    SelectionContract {
        largest: bool,
        flip: bool,
        promises_largest: bool,
        descending: bool,
    },
    /// For all first-seen (integer key, natural count) rows, compare the
    /// ordered keys or short failure. The reference k sets the strict take;
    /// the candidate k bounds the number of rows retained by selection.
    StablePrefix {
        reference: Ranking,
        candidate: Ranking,
    },
    /// `k` belongs to strict take. `limit` is the optimized producer's quota.
    VectorPrefix {
        op: VectorOp,
        k: usize,
        limit: usize,
    },
}

#[derive(Clone, Debug)]
pub struct ContractSite {
    pub name: String,
    pub quota: Option<usize>,
    pub claim: Claim,
}

impl ContractSite {
    pub(crate) fn frequency(
        name: &str,
        ops: &[Op],
        promises: &[Predicate],
        template: bool,
    ) -> Option<Self> {
        let [Op::Frequencies, Op::KeysByCount { descending }, Op::Take(k)] = ops else {
            return None;
        };
        let most = promises.contains(&Predicate::Frequent(true));
        if promises.len() != 3
            || !promises.contains(&Predicate::FirstTies)
            || !promises.contains(&Predicate::Frequent(*descending))
            || !promises.contains(&Predicate::FrequencyOrder(*descending))
        {
            return None;
        }
        Some(Self {
            name: name.into(),
            quota: (!template).then_some(*k),
            claim: Claim::FrequencyContract {
                descending: *descending,
                most,
            },
        })
    }

    pub(crate) fn selection(
        name: &str,
        ops: &[Op],
        promises: &[Predicate],
        template: bool,
        filtered: bool,
    ) -> Option<Self> {
        use Op::*;
        use Predicate::*;
        let (largest, flip, k) = match ops {
            [Sort, Take(k)] => (false, false, *k),
            [Sort, Take(k), Reverse] => (false, true, *k),
            [Sort, Reverse, Take(k)] => (true, false, *k),
            [Sort, Reverse, Take(k), Reverse] => (true, true, *k),
            _ => return Composition::site(name, ops, promises, template, filtered),
        };
        if filtered {
            return None;
        }
        let promises_largest = promises.contains(&Largest);
        let descending = promises.contains(&Desc);
        // A degenerate concrete case (e.g. k=1) can satisfy both orders.
        // Only admit the contract that holds for the whole family.
        if promises.len() != 2
            || !promises.contains(if largest { &Largest } else { &Smallest })
            || !promises.contains(if largest ^ flip { &Desc } else { &Asc })
        {
            return None;
        }
        Some(Self {
            name: name.into(),
            quota: (!template).then_some(k),
            claim: Claim::SelectionContract {
                largest,
                flip,
                promises_largest,
                descending,
            },
        })
    }
}

impl Graph {
    pub(crate) fn selection_site(&self, name: &str) -> Option<ContractSite> {
        let [(_, out)] = self.outputs.as_slice() else {
            return None;
        };
        if !matches!(self.contracts.len(), 4 | 5) {
            return None;
        }
        let ops = self.pipeline_ops(0, *out, 0, self.nodes.len()).ok()?;
        let mut req = None;
        let mut distinct = None;
        let mut len = None;
        let mut promises = vec![];
        for c in &self.contracts {
            match (&c.output, c.predicate) {
                (None, Predicate::AtLeast(n)) => req = Some((n, false)),
                (None, Predicate::PositiveCount(n)) => req = Some((n, true)),
                (None, Predicate::DistinctCount(n)) => distinct = Some(n),
                (Some(_), Predicate::Length(n)) => len = Some(n),
                (Some(_), p) => promises.push(p),
                _ => return None,
            }
        }
        if let Some(k) = distinct {
            let site = ContractSite::frequency(name, &ops, &promises, false)?;
            return (site.quota == Some(k) && len == Some(k)).then_some(site);
        }
        if self.contracts.len() != 4 {
            return None;
        }
        let (k, filtered) = req?;
        let site = ContractSite::selection(name, &ops, &promises, false, filtered)?;
        (site.quota == Some(k) && Some(k) == len).then_some(site)
    }

    // Project only the declarations belonging to this field. The common
    // domain may guarantee a larger quota than this branch consumes.
    pub(crate) fn field_site(&self, name: &str, slot: usize) -> Option<ContractSite> {
        use Predicate::*;
        let mut ops = self.branch(slot);
        let mut promises = vec![];
        let mut len = None;
        for c in self
            .contracts
            .iter()
            .filter(|c| c.output.as_deref() == Some(name))
        {
            match c.predicate {
                Length(k) if len.is_none() => len = Some(k),
                p => promises.push(p),
            }
        }
        let k = len?;
        let frequency = ops.contains(&Op::Frequencies);
        let filtered = ops.contains(&Op::Positive);
        // Match only adjacent strict takes. Recheck both concrete quotas on
        // every edit before asking for the universal projection theorem.
        let cap = ops
            .windows(2)
            .position(|w| matches!(w, [Op::Take(_), Op::Take(_)]))
            .map(|i| match ops.remove(i) {
                Op::Take(n) => n,
                _ => unreachable!(),
            });
        let required = cap.unwrap_or(k);
        if k > required {
            return None;
        }
        let enough = self.contracts.iter().any(|c| {
            c.output.is_none()
                && match c.predicate {
                    DistinctCount(n) if frequency => n >= required,
                    PositiveCount(n) if filtered => n >= required,
                    AtLeast(n) if !frequency && !filtered => n >= required,
                    _ => false,
                }
        });
        if !enough {
            return None;
        }
        let field = format!("entry.{name}");
        let mut site = if frequency {
            ContractSite::frequency(&field, &ops, &promises, false)?
        } else {
            ContractSite::selection(&field, &ops, &promises, false, filtered)?
        };
        if let Some(cap) = cap {
            site.claim = match site.claim {
                Claim::FrequencyContract { descending, most } => {
                    Claim::ProjectedFrequency { descending, most }
                }
                _ => {
                    let tail = &ops[usize::from(filtered)..];
                    if (filtered && ops.first() != Some(&Op::Positive))
                        || !matches!(
                            tail,
                            [Op::Sort, Op::Take(_)] | [Op::Sort, Op::Take(_), Op::Reverse]
                        )
                    {
                        return None;
                    }
                    Claim::ProjectedSort {
                        filtered,
                        reverse: tail.len() == 3,
                    }
                }
            };
            site.name.push_str(&format!(" via take {cap}"));
        }
        (site.quota == Some(k)).then_some(site)
    }

    pub fn contract_sites(&self) -> Vec<ContractSite> {
        self.entry_contract_sites()
            .into_iter()
            .map(|(site, _)| site)
            .chain(self.helper_selections.iter().cloned())
            .collect()
    }

    fn entry_contract_sites(&self) -> Vec<(ContractSite, Vec<usize>)> {
        let mut sites = vec![];
        if self.outputs.len() > 1 {
            let mut tables = BTreeMap::<usize, Vec<(&str, usize)>>::new();
            for (name, slot) in &self.outputs {
                if let Some(site) = self.field_site(name, *slot) {
                    if matches!(
                        site.claim,
                        Claim::FrequencyContract { .. } | Claim::ProjectedFrequency { .. }
                    ) {
                        let mut rank = self.nodes[*slot - 1].source;
                        if matches!(site.claim, Claim::ProjectedFrequency { .. }) {
                            rank = self.nodes[rank - 1].source;
                        }
                        let table = self.nodes[rank - 1].source;
                        tables.entry(table).or_default().push((name, *slot));
                    }
                    sites.push((site, vec![*slot]));
                }
            }
            for (id, fields) in tables {
                if fields.len() > 1 {
                    let (names, slots): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
                    sites.push((
                        ContractSite {
                            name: format!("%{id} → {}", names.join(", ")),
                            quota: None,
                            claim: Claim::SharedFrequency,
                        },
                        slots,
                    ));
                }
            }
        } else if let Some(site) = self.selection_site("entry") {
            sites.push((site, vec![self.outputs[0].1]));
        }
        sites
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub producer: usize,
    pub take: usize,
    pub claim: Claim,
}

#[derive(Clone, Debug)]
pub struct Evidence {
    pub checker: String,
    pub rule: &'static str,
    pub axioms: Vec<String>,
}

pub type Batch = BTreeMap<Claim, Evidence>;

/// One fixed prover environment per session. Only return success if *all*
/// claims passed. A failed batch issues no receipts.
pub trait Backend {
    fn check(&mut self, claims: &[Claim]) -> Result<Batch, String>;
    /// Origin of evidence in the last successful batch, if loaded from disk.
    fn cached_id(&self, _claim: Claim) -> Option<String> {
        None
    }
}

#[derive(Clone, Debug)]
pub struct Receipt {
    pub cached_id: Option<String>,
    pub claim: Claim,
    pub evidence: Evidence,
    pub issued_on: usize,
}

#[derive(Debug)]
pub struct Report {
    /// Source snapshot at which these theorem receipts were applied.
    pub source_id: Option<blake3::Hash>,
    pub source_edition: Option<&'static str>,
    pub cached: usize,
    pub revision: usize,
    pub sites: Vec<Site>,
    pub contracts: Vec<ContractSite>,
    pub receipts: Vec<Receipt>,
    pub retained: usize,
    pub restored: usize,
    pub checked: usize,
    pub inactive: Vec<Claim>,
    pub operations: usize,
    pub changed: usize,
    pub elapsed: Duration,
}

/// Session reuse is local; backends may supply persistent evidence. A graph with no
/// eligible sites still updates the active set. A rejected batch commits nothing.
pub struct Session<B> {
    backend: B,
    receipts: BTreeMap<Claim, Receipt>,
    active: BTreeSet<Claim>,
    revision: usize,
    previous: Vec<(usize, Op)>,
}

impl<B: Backend> Session<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            receipts: BTreeMap::new(),
            active: BTreeSet::new(),
            revision: 0,
            previous: Vec::new(),
        }
    }

    pub fn check(&mut self, graph: &Graph) -> Result<Report, String> {
        self.verify(graph, graph.contract_sites())
    }

    pub fn check_source(&mut self, graph: &Graph, id: blake3::Hash) -> Result<Report, String> {
        self.check_source_edition(graph, id, crate::modules::EDITION)
    }

    pub fn check_source_edition(
        &mut self,
        graph: &Graph,
        id: blake3::Hash,
        edition: &str,
    ) -> Result<Report, String> {
        let edition = crate::modules::supported_edition(edition)?;
        let mut report = self.check(graph)?;
        report.source_id = Some(id);
        report.source_edition = Some(edition);
        Ok(report)
    }

    /// Certify supported templates before any caller or quota is known.
    pub fn certify(&mut self, library: &Library) -> Result<Report, String> {
        self.verify(&Graph::default(), library.contract_sites())
    }

    fn verify(&mut self, graph: &Graph, contracts: Vec<ContractSite>) -> Result<Report, String> {
        let start = Instant::now();
        let sites = graph.obligations();
        let active: BTreeSet<_> = sites
            .iter()
            .map(|s| s.claim)
            .chain(contracts.iter().map(|s| s.claim))
            .collect();
        let pending: Vec<_> = active
            .iter()
            .copied()
            .filter(|c| !self.receipts.contains_key(c))
            .collect();
        let revision = self.revision + 1;
        let mut cached = 0;
        if !pending.is_empty() {
            let evidence = self.backend.check(&pending)?;
            if !evidence.keys().copied().eq(pending.iter().copied()) {
                return Err("checker returned evidence for a different set of claims".into());
            }
            for (claim, evidence) in evidence {
                let cached_id = self.backend.cached_id(claim);
                cached += usize::from(cached_id.is_some());
                self.receipts.insert(
                    claim,
                    Receipt {
                        cached_id,
                        claim,
                        evidence,
                        issued_on: revision,
                    },
                );
            }
        }
        let retained = active.intersection(&self.active).count();
        let inactive = self.active.difference(&active).copied().collect();
        let restored = active.len() - retained - pending.len();
        let receipts = active.iter().map(|c| self.receipts[c].clone()).collect();
        self.active = active;
        self.revision = revision;

        // Positional graph diff for diagnostics only. Propagate both input
        // edges in topological order. Slot zero is always the external input.
        let mut dirty = vec![false];
        for (i, node) in graph.nodes.iter().enumerate() {
            let changed = self
                .previous
                .get(i)
                .is_none_or(|(source, op)| *source != node.source || *op != node.op)
                || dirty[node.source]
                || matches!(node.op,Op::Binary(_,rhs) if dirty[rhs]);
            dirty.push(changed);
        }
        self.previous = graph
            .nodes
            .iter()
            .map(|n| (n.source, n.op.clone()))
            .collect();
        Ok(Report {
            source_id: None,
            source_edition: None,
            revision,
            sites,
            contracts,
            receipts,
            retained,
            restored,
            cached,
            checked: pending.len() - cached,
            inactive,
            operations: graph.nodes.len(),
            changed: dirty.into_iter().filter(|x| *x).count(),
            elapsed: start.elapsed(),
        })
    }
}

impl Claim {
    pub fn is_projection(self) -> bool {
        matches!(
            self,
            Self::ProjectedSort { .. } | Self::ProjectedFrequency { .. }
        )
    }
    pub fn is_contract(self) -> bool {
        self.is_projection()
            || matches!(
                self,
                Self::SelectionContract { .. }
                    | Self::Composed(_)
                    | Self::FrequencyContract { .. }
                    | Self::SharedFrequency
            )
    }
}

impl fmt::Display for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (reference, candidate) = match self {
            Self::ProjectedFrequency { descending, most } => {
                return write!(
                    f,
                    "frequency prefix ∀ k ≤ cap (descending={descending}, most={most})"
                );
            }
            Self::ProjectedSort { filtered, reverse } => {
                return write!(
                    f,
                    "sorted prefix ∀ k ≤ cap (positive={filtered}, reverse={reverse})"
                );
            }
            Self::Composed(c) => return c.fmt(f),
            Self::SharedFrequency => return f.write_str("shared frequency table ∀ requests"),
            Self::FrequencyContract { descending, most } => {
                return write!(
                    f,
                    "stable frequency ∀ k (descending={descending}, most={most})"
                );
            }
            Self::SelectionContract {
                largest,
                flip,
                promises_largest,
                descending,
            } => {
                return write!(
                    f,
                    "selection ∀ k (largest={largest}, flip={flip}, promises largest={promises_largest}, descending={descending})"
                );
            }
            Self::VectorPrefix { op, k, limit } => {
                let operation = match op {
                    VectorOp::Sort => "bounded smallest",
                    VectorOp::Reverse => "reversed suffix",
                    VectorOp::Positive => "early positive scan",
                };
                write!(f, "{operation} k={k}")?;
                if limit != k {
                    write!(f, " (limit {limit})")?;
                }
                return Ok(());
            }
            Self::StablePrefix {
                reference,
                candidate,
            } => (reference, candidate),
        };
        let direction = |r: &Ranking| if r.descending { "desc" } else { "asc" };
        write!(f, "stable {} k={}", direction(reference), reference.k)?;
        if reference != candidate {
            write!(f, " vs {} k={}", direction(candidate), candidate.k)?;
        }
        Ok(())
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(id) = self.source_id {
            writeln!(f, "Resolved source: {id}")?;
        }
        if let Some(edition) = self.source_edition {
            writeln!(f, "Source edition: {edition}")?;
        }
        writeln!(
            f,
            "Revision {}: {} operations, {} new or affected; {} prefix sites",
            self.revision,
            self.operations,
            self.changed,
            self.sites.len()
        )?;
        writeln!(
            f,
            "Claims: {} retained, {} restored, {} checked, {} inactive, {} from disk ({:.3} ms)",
            self.retained,
            self.restored,
            self.checked,
            self.inactive.len(),
            self.cached,
            self.elapsed.as_secs_f64() * 1000.0
        )?;
        for r in &self.receipts {
            writeln!(
                f,
                "  {}: {} / {}, {} on revision {} (axioms: {})",
                r.claim,
                r.evidence.checker,
                r.evidence.rule,
                r.cached_id
                    .as_ref()
                    .map_or_else(|| "checked".into(), |id| format!("loaded {id} from disk")),
                r.issued_on,
                r.evidence.axioms.join(", ")
            )?;
        }
        for c in &self.inactive {
            writeln!(f, "  {c}: no longer required")?;
        }
        Ok(())
    }
}

pub mod lean {
    use super::{Claim, Ranking, VectorOp};

    pub fn theorem(claim: Claim) -> &'static str {
        match claim {
            Claim::ProjectedFrequency { .. } => "projected frequency proof",
            Claim::ProjectedSort { .. } => "projected sort proof",
            Claim::Composed(_) => "composed selection proof",
            Claim::SharedFrequency => "StableTop.Flow.sharedRanks",
            Claim::FrequencyContract { .. } => "composed frequency proof",
            Claim::SelectionContract { .. } => "StableTop.selection_contract",
            Claim::StablePrefix { .. } => "StableTop.correct",
            Claim::VectorPrefix { op, .. } => match op {
                VectorOp::Sort => "StableTop.smallest_correct",
                VectorOp::Reverse => "StableTop.reverse_correct",
                VectorOp::Positive => "StableTop.positive_correct",
            },
        }
    }

    pub fn example(claim: Claim) -> String {
        match claim {
            Claim::ProjectedFrequency{descending,most}=>format!(
                "example (k cap : Nat) (xs : List Int) (fit : k ≤ cap) (h : cap ≤ (firstKeys xs).length) :
    let sorted := (frequencyRows xs).mergeSort (rank {descending})
    let ys := (sorted.take k).map Prod.fst
    (strictKeys cap sorted).bind (strict k) = some ys ∧
      ys.length = k ∧ FrequencyResult {most} xs ys := by
  have r := Flow.rankKeys {descending} (Flow.frequencies xs)
  have enough := Nat.le_trans h (Nat.le_of_eq r.2.2.1.symm)
  dsimp only
  rw [projectKeys fit enough]
  exact Flow.takeKeys r (Nat.le_trans fit h)"),
            Claim::ProjectedSort{filtered,reverse}=>{
                let (base,bound,pool)=if filtered{
                    ("(xs.filter positive)","xs.countP positive","  rw [List.countP_eq_length_filter] at h\n  have p := Flow.sort (Flow.filter (Flow.start xs))")
                }else{("xs","xs.length","  have p := Flow.sort (Flow.start xs)")};
                let (suffix,pick)=if reverse{(".reverse","Flow.reversePick pick")}else{("","pick")};
                format!("example (k cap : Nat) (xs : List Int) (fit : k ≤ cap) (h : cap ≤ {bound}) :
    let sorted := {base}.mergeSort ascending
    let ys := (sorted.take k){suffix}
    (strict cap sorted).bind (strict k) = some (sorted.take k) ∧
      ys.length = k ∧ Selects false {base} ys ∧ Ordered {reverse} ys := by
{pool}
  have enough := Nat.le_trans h (Nat.le_of_eq p.1.length_eq.symm)
  obtain ⟨ok, pick⟩ := Flow.take p (Nat.le_trans fit h)
  exact ⟨(projectPrefix fit enough).trans ok, {pick}⟩")
            }
            Claim::Composed(c) => c.example(),
            Claim::SharedFrequency=>"example (xs : List Int) (qs : List (Bool × Nat)) :\n    let rows := frequencyRows xs\n    qs.map (Flow.answer rows) = qs.map (fun q => Flow.answer (frequencyRows xs) q) ∧\n    ∀ q ∈ qs, q.2 ≤ (firstKeys xs).length →\n      ∃ ys, Flow.answer rows q = some ys ∧ ys.length = q.2 ∧ FrequencyResult q.1 xs ys :=\n  Flow.sharedRanks (Flow.frequencies xs) qs".into(),
            Claim::FrequencyContract { descending, most } => format!(
                "example (k : Nat) (xs : List Int) (h : k ≤ (firstKeys xs).length) :\n    let sorted := (frequencyRows xs).mergeSort (rank {descending})\n    let ys := (sorted.take k).map Prod.fst\n    strictKeys k sorted = some ys ∧ ys.length = k ∧ FrequencyResult {most} xs ys := by\n  have table := Flow.frequencies xs\n  have ranked := Flow.rankKeys {descending} table\n  exact Flow.takeKeys ranked h"
            ),
            Claim::SelectionContract {
                largest,
                flip,
                promises_largest,
                descending,
            } => format!(
                "example (k : Nat) (xs : List Int) (h : k ≤ xs.length) :\n    let sorted := orient {largest} (xs.mergeSort ascending)\n    let ys := orient {flip} (sorted.take k)\n    (strict k sorted).map (orient {flip}) = some ys ∧\n      ys.length = k ∧ Selects {promises_largest} xs ys ∧ Ordered {descending} ys :=\n  selection_contract {largest} {flip} k xs h"
            ),
            Claim::StablePrefix {
                reference:
                    Ranking {
                        descending: reference,
                        k: required,
                    },
                candidate: Ranking { descending, k },
            } => format!(
                "example (rows : List Row) :\n    strictKeys {required} (bounded (rank {descending}) {k} rows) =\n    strictKeys {required} (rows.mergeSort (rank {reference})) :=\n  correct {reference} {required} rows"
            ),
            Claim::VectorPrefix { op, k, limit } => {
                let (producer, reference) = match op {
                    VectorOp::Sort => ("bounded ascending", "xs.mergeSort ascending"),
                    VectorOp::Reverse => ("reversedSuffix", "xs.reverse"),
                    VectorOp::Positive => ("matchesUpTo", "xs.filter positive"),
                };
                format!(
                    "example (xs : List Int) :\n    strict {k} ({producer} {limit} xs) = strict {k} ({reference}) :=\n  {} {k} xs",
                    theorem(claim)
                )
            }
        }
    }
}
