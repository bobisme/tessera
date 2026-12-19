//! Claims are independent of source locations, graph numbering and prover syntax.
//! A site must be rediscovered on every graph, even when its claim is reusable.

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

pub struct Evidence {
    pub checker: String,
    pub rule: &'static str,
}

/// One fixed prover environment per session. Only return success if *all*
/// claims passed. A failed batch issues no receipts.
pub trait Backend {
    fn check(&mut self, claims: &[Claim]) -> Result<Evidence, String>;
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
