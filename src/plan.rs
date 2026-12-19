use super::{Graph, Op, Value};
use crate::verification::{Claim, Ranking, Site, lean};
use std::fmt::Write;

// Linear insertion per row; keep large cutoffs on the full sort path.
const MAX_PREFIX: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Bounded {
    descending: bool,
    k: usize,
    consumer: usize,
}

impl Bounded {
    pub(super) fn apply(self, rows: &[(i64, usize)]) -> Value {
        let mut best: Vec<(i64, usize)> = Vec::with_capacity(self.k);
        // StableTop.place: earlier input rows go before equal counts.
        for &(key, count) in rows.iter().rev() {
            let at = best.partition_point(|&(_, other)| {
                if self.descending {
                    other > count
                } else {
                    other < count
                }
            });
            if at < self.k {
                if best.len() == self.k {
                    best.pop();
                }
                best.insert(at, (key, count));
            }
        }
        Value::Vector(best.into_iter().map(|row| row.0).collect())
    }
}

impl Graph {
    pub(super) fn ranking_choices(&self) -> Vec<Option<Bounded>> {
        let mut uses = vec![0usize; self.nodes.len() + 1];
        for node in &self.nodes {
            uses[node.source] += 1;
            if let Op::Binary(_, rhs) = node.op {
                uses[rhs] += 1;
            }
        }
        for (_, id) in &self.outputs {
            uses[*id] += 1;
        }
        let mut choices = vec![None; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate() {
            let Op::Take(k) = node.op else { continue };
            if node.source == 0 || uses[node.source] != 1 || k > MAX_PREFIX {
                continue;
            }
            let rank = node.source - 1;
            if let Op::KeysByCount { descending } = self.nodes[rank].op {
                choices[rank] = Some(Bounded {
                    descending,
                    k,
                    consumer: i + 1,
                });
            }
        }
        choices
    }

    pub fn obligations(&self) -> Vec<Site> {
        let mut sites = Vec::new();
        for (index, choice) in self.ranking_choices().into_iter().enumerate() {
            let Some(choice) = choice else { continue };
            let Op::KeysByCount { descending } = self.nodes[index].op else {
                unreachable!()
            };
            let Op::Take(k) = self.nodes[choice.consumer - 1].op else {
                unreachable!()
            };
            sites.push(Site {
                rank: index + 1,
                take: choice.consumer,
                claim: Claim::StablePrefix {
                    reference: Ranking { descending, k },
                    candidate: Ranking {
                        descending: choice.descending,
                        k: choice.k,
                    },
                },
            });
        }
        sites
    }

    /// Render the same choices used by run. A Lean claim covers just the local
    /// list transformation; graph use counts and the Rust kernel remain trusted.
    pub fn plan(&self, lean: bool) -> String {
        let mut out = if lean {
            String::from("import StableTop\nopen StableTop\n")
        } else {
            String::new()
        };
        let sites = self.obligations();
        for &Site {
            rank: id,
            take: consumer,
            claim,
        } in &sites
        {
            if lean {
                writeln!(
                    out,
                    "\n-- rank %{id}, take %{consumer}\n{}",
                    lean::example(claim)
                )
                .unwrap();
            } else {
                let Claim::StablePrefix {
                    candidate: Ranking { descending, k },
                    ..
                } = claim;
                let dir = if descending { "desc" } else { "asc" };
                writeln!(out,"%{id} → %{consumer}: stable bounded ranking ({dir}, k={k}); single use, strict take").unwrap();
            }
        }
        if sites.is_empty() {
            if lean {
                out.push_str("-- ");
            }
            out.push_str("Reference plan: no eligible bounded ranking.");
        } else if !lean {
            out.push_str("Rule: StableTop.correct (Lean list model). Rust execution and graph matching tested separately.");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::parse;

    #[test]
    fn compare_ordered_results_and_failures() {
        for dir in ["asc", "desc"] {
            for k in 0..=5 {
                let g = parse(&format!(
                    "f(x) ← x → frequencies → keysByCount({dir}) → take {k}"
                ))
                .unwrap();
                assert!(g.ranking_choices()[1].is_some());
                for n in 0..=6 {
                    for mut digits in 0..4usize.pow(n) {
                        let xs: Vec<_> = (0..n)
                            .map(|_| {
                                let x = digits % 4;
                                digits /= 4;
                                x as i64 - 2
                            })
                            .collect();
                        let reference = g.evaluate(xs.clone()).map(|mut v| v.pop().unwrap());
                        let actual = g.execute(xs.clone(), true).map(|mut v| v.pop().unwrap());
                        assert_eq!(reference, actual, "{dir} {k} {xs:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn keep_visible_and_shared_rankings() {
        for body in [
            "⟨all: r ∥ top: r → take 2⟩",
            "⟨top: r → take 2 ∥ both: x + r⟩",
            "r → take 17",
            "r → reverse → take 2",
        ] {
            let g = parse(&format!(
                "f(x) ← r ← x → frequencies → keysByCount(desc) {body}"
            ))
            .unwrap();
            assert!(g.ranking_choices().iter().all(Option::is_none), "{body}");
        }
        let g = parse(include_str!("../examples/day1.tes")).unwrap();
        assert_eq!(g.plan(true).matches("example ").count(), 2);
        assert_eq!(
            g.run(vec![2, 3, 5, 7], true)
                .unwrap()
                .matches("Int[4] = [2, 3, 5, 7]")
                .count(),
            3
        );
        assert_eq!(
            g.plan(true),
            parse(include_str!("../examples/day1-glyph.tes"))
                .unwrap()
                .plan(true)
        );
    }
}
