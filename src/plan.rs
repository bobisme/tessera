use super::{Graph, Op, Value};
use crate::verification::{Claim, Ranking, Site, VectorOp, lean};
use std::fmt::Write;
mod explain;
pub use explain::Explanation;

// Linear insertion per row; keep large cutoffs on the full sort path.
const MAX_PREFIX: usize = 16;

fn smallest<T: Copy>(rows: &[T], k: usize, before: impl Fn(T, T) -> bool) -> Vec<T> {
    let mut best = Vec::with_capacity(k);
    if k == 0 {
        return best;
    }
    // Scan from the right and insert before ties, preserving input order.
    for &row in rows.iter().rev() {
        let at = best.partition_point(|&other| before(other, row));
        if at < k {
            if best.len() == k {
                best.pop();
            }
            best.insert(at, row);
        }
    }
    best
}

impl Claim {
    pub(super) fn apply(self, input: &Value) -> Value {
        let output = match (self, input) {
            (
                Claim::StablePrefix {
                    candidate: Ranking { descending, k },
                    ..
                },
                Value::Counts(rows),
            ) => smallest(
                rows,
                k,
                |a, b| if descending { a.1 > b.1 } else { a.1 < b.1 },
            )
            .into_iter()
            .map(|row| row.0)
            .collect(),
            (Claim::VectorPrefix { op, limit, .. }, Value::Vector(xs)) => match op {
                VectorOp::Sort => smallest(xs, limit, |a, b| a < b),
                VectorOp::Reverse => xs.iter().rev().take(limit).copied().collect(),
                VectorOp::Positive => xs.iter().copied().filter(|x| *x > 0).take(limit).collect(),
            },
            _ => unreachable!("typed prefix producer"),
        };
        Value::Vector(output)
    }
}

impl Graph {
    pub(crate) fn use_counts(&self) -> Vec<usize> {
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
        uses
    }

    pub fn obligations(&self) -> Vec<Site> {
        let uses = self.use_counts();
        let mut sites = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            let Op::Take(k) = node.op else { continue };
            if node.source == 0 || uses[node.source] != 1 {
                continue;
            }
            let vector = |op| Claim::VectorPrefix { op, k, limit: k };
            let claim = match self.nodes[node.source - 1].op {
                Op::KeysByCount { descending } if k <= MAX_PREFIX => Claim::StablePrefix {
                    reference: Ranking { descending, k },
                    candidate: Ranking { descending, k },
                },
                Op::Sort if k <= MAX_PREFIX => vector(VectorOp::Sort),
                Op::Reverse => vector(VectorOp::Reverse),
                Op::Positive => vector(VectorOp::Positive),
                _ => continue,
            };
            sites.push(Site {
                producer: node.source,
                take: i + 1,
                claim,
            });
        }
        sites
    }

    pub fn plan(&self, lean: bool) -> String {
        let mut out = if lean {
            String::from("import StableTop\nopen StableTop\n")
        } else {
            String::new()
        };
        let sites = self.obligations();
        if lean {
            let mut seen = std::collections::BTreeSet::new();
            for site in self.contract_sites() {
                if seen.insert(site.claim) {
                    writeln!(
                        out,
                        "\n-- Universal selection contract\n{}",
                        lean::example(site.claim)
                    )
                    .unwrap();
                }
            }
        }
        for &Site {
            producer,
            take,
            claim,
        } in &sites
        {
            if lean {
                writeln!(
                    out,
                    "\n-- producer %{producer}, take %{take}\n{}",
                    lean::example(claim)
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "%{producer} → %{take}: {claim}; single use, strict take ({})",
                    lean::theorem(claim)
                )
                .unwrap();
            }
        }
        let mut distance = false;
        for (i, node) in self.nodes.iter().enumerate() {
            if let Op::SelectRank(r) = node.op {
                if lean {
                    out.push_str("#check Graph.Quantile.certified\n");
                } else {
                    writeln!(out,"%{}: {r}; partition at the selected rank instead of sorting the entire input",i+1).unwrap();
                }
            }
            if matches!(&node.op,Op::Indexed(p) if p.is_distance()) {
                distance = true;
                if lean {
                    out.push_str("#check Graph.Report.Distance.checked\n");
                } else {
                    writeln!(out,"%{}: ordered pair distance O(n²) → O(n); centered on first value, checked row bound (Graph.Report.Distance.checked)",i+1).unwrap();
                }
            }
        }
        if sites.is_empty() && !distance {
            if lean {
                out.push_str("-- ");
            }
            out.push_str("Reference plan: no eligible prefix rewrite.");
        } else if !lean {
            out.push_str("Lean list model. Rust execution and graph matching tested separately.");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use crate::parse;

    #[test]
    fn compare_ordered_results_and_failures() {
        for producer in [
            "frequencies → keysByCount(asc)",
            "frequencies → keysByCount(desc)",
            "sort",
            "reverse",
            "positive",
        ] {
            for k in 0..=5 {
                let g = parse(&format!("f(x) ← x → {producer} → take {k}")).unwrap();
                assert_eq!(g.obligations().len(), 1);
                let check = |xs: Vec<i64>| {
                    let reference = g.evaluate(xs.clone()).map(|mut v| v.pop().unwrap());
                    let actual = g.execute(xs.clone(), true).map(|mut v| v.pop().unwrap());
                    assert_eq!(reference, actual, "{producer} {k} {xs:?}");
                };
                check(vec![i64::MAX, i64::MIN, 0, 1, 2, 2, 3, 4, 5, 6]);
                for n in 0..=6 {
                    for mut digits in 0..4usize.pow(n) {
                        check(
                            (0..n)
                                .map(|_| {
                                    let x = digits % 4;
                                    digits /= 4;
                                    x as i64 - 1
                                })
                                .collect(),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn keep_visible_and_shared_producers() {
        for producer in [
            "frequencies → keysByCount(desc)",
            "sort",
            "reverse",
            "positive",
        ] {
            for body in ["⟨all:r ∥ top:r → take 2⟩", "⟨top:r → take 2 ∥ both:x + r⟩"]
            {
                let g = parse(&format!("f(x) ← r ← x → {producer} {body}")).unwrap();
                assert!(g.obligations().is_empty(), "{producer} {body}");
            }
            let g = parse(&format!("f(x) ← x → {producer} → take 17")).unwrap();
            assert_eq!(
                g.obligations().is_empty(),
                !matches!(producer, "reverse" | "positive")
            );
        }
        let g = parse("f(x) ← x → frequencies → keysByCount(desc) → reverse → take 2").unwrap();
        assert_eq!(g.obligations()[0].producer, 3);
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
