//! Claims are independent of source locations, graph numbering and prover syntax.
//! A site must be rediscovered on every graph, even when its claim is reusable.

use crate::{Graph, Op};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Ranking {
    pub descending: bool,
    pub k: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Claim {
    /// For all first-seen (integer key, natural count) rows, compare the
    /// ordered keys or short failure. The reference k sets the strict take;
    /// the candidate k bounds the number of rows retained by selection.
    StablePrefix {
        reference: Ranking,
        candidate: Ranking,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub rank: usize,
    pub take: usize,
    pub claim: Claim,
}

#[derive(Clone, Debug)]
pub struct Evidence {
    pub checker: String,
    pub rule: &'static str,
    pub axioms: Vec<String>,
}

/// One fixed prover environment per session. Only return success if *all*
/// claims passed. A failed batch issues no receipts.
pub trait Backend {
    fn check(&mut self, claims: &[Claim]) -> Result<Evidence, String>;
}

#[derive(Clone, Debug)]
pub struct Receipt {
    pub claim: Claim,
    pub evidence: Evidence,
    pub issued_on: usize,
}

#[derive(Debug)]
pub struct Report {
    pub revision: usize,
    pub sites: Vec<Site>,
    pub receipts: Vec<Receipt>,
    pub retained: usize,
    pub restored: usize,
    pub checked: usize,
    pub inactive: Vec<Claim>,
    pub operations: usize,
    pub changed: usize,
    pub elapsed: Duration,
}

/// Receipts never leave this backend's lifetime for reuse. A graph with no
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
        let start = Instant::now();
        let sites = graph.obligations();
        let active: BTreeSet<_> = sites.iter().map(|s| s.claim).collect();
        let pending: Vec<_> = active
            .iter()
            .copied()
            .filter(|c| !self.receipts.contains_key(c))
            .collect();
        let revision = self.revision + 1;
        if !pending.is_empty() {
            let evidence = self.backend.check(&pending)?;
            for &claim in &pending {
                self.receipts.insert(
                    claim,
                    Receipt {
                        claim,
                        evidence: evidence.clone(),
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
            revision,
            sites,
            receipts,
            retained,
            restored,
            checked: pending.len(),
            inactive,
            operations: graph.nodes.len(),
            changed: dirty.into_iter().filter(|x| *x).count(),
            elapsed: start.elapsed(),
        })
    }
}

impl fmt::Display for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::StablePrefix {
            reference,
            candidate,
        } = self;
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
        writeln!(
            f,
            "Revision {}: {} operations, {} new or affected; {} ranking sites",
            self.revision,
            self.operations,
            self.changed,
            self.sites.len()
        )?;
        writeln!(
            f,
            "Claims: {} retained, {} restored, {} checked, {} inactive ({:.3} ms)",
            self.retained,
            self.restored,
            self.checked,
            self.inactive.len(),
            self.elapsed.as_secs_f64() * 1000.0
        )?;
        for r in &self.receipts {
            writeln!(
                f,
                "  {}: {} / {}, checked on revision {} (axioms: {})",
                r.claim,
                r.evidence.checker,
                r.evidence.rule,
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
    use super::{Claim, Ranking};

    pub fn example(claim: Claim) -> String {
        let Claim::StablePrefix {
            reference:
                Ranking {
                    descending: reference,
                    k: required,
                },
            candidate: Ranking { descending, k },
        } = claim;
        format!(
            "example (rows : List Row) :\n    strictKeys {required} (bounded (rank {descending}) {k} rows) =\n    strictKeys {required} (rows.mergeSort (rank {reference})) :=\n  correct {reference} {required} rows"
        )
    }
}
