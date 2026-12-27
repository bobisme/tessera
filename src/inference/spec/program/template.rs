//! A single compile-time natural-number parameter shared by the input
//! bound, output length and strict take. No runtime parameter is introduced.
use super::{Graph, Library, MAX_OPS, Op, Predicate, spelling};

pub(super) struct Template {
    ops: Vec<Op>,
    promises: Vec<Predicate>,
}

impl Template {
    pub(super) fn contract_site(&self, name: &str) -> Option<crate::verification::ContractSite> {
        if self.ops.contains(&Op::Frequencies) {
            return crate::verification::ContractSite::frequency(
                name,
                &self.ops,
                &self.promises,
                true,
            );
        }
        crate::verification::ContractSite::selection(
            name,
            &self.ops,
            &self.promises,
            true,
            self.ops.contains(&Op::Positive),
        )
    }
    // Only erase a literal when all three typed positions agree. Other
    // predicates and the entire operator spine must match across examples.
    pub(super) fn abstract_graph(g: &Graph) -> Option<(Self, usize)> {
        let ops = g.pipeline_ops(0, g.outputs[0].1, 0, g.nodes.len()).ok()?;
        if ops.len() > MAX_OPS {
            return None;
        }
        let mut takes = ops
            .iter()
            .filter_map(|op| if let Op::Take(n) = op { Some(*n) } else { None });
        let k = takes.next()?;
        if takes.next().is_some() {
            return None;
        }
        let mut clauses = g.contracts.iter();
        let req = clauses.next()?;
        let len = clauses.next()?;
        let bound = if ops.contains(&Op::Frequencies) {
            Predicate::DistinctCount(k)
        } else if ops.contains(&Op::Positive) {
            Predicate::PositiveCount(k)
        } else {
            Predicate::AtLeast(k)
        };
        if req.output.is_some()
            || req.predicate != bound
            || len.output.as_deref() != Some("result")
            || len.predicate != Predicate::Length(k)
        {
            return None;
        }
        let mut promises = vec![];
        for c in clauses {
            if c.output.as_deref() != Some("result")
                || !matches!(
                    c.predicate,
                    Predicate::Smallest
                        | Predicate::Largest
                        | Predicate::SmallestPositive
                        | Predicate::LargestPositive
                        | Predicate::Frequent(_)
                        | Predicate::FrequencyOrder(_)
                        | Predicate::FirstTies
                        | Predicate::Submultiset
                        | Predicate::Asc
                        | Predicate::Desc
                )
            {
                return None;
            }
            promises.push(c.predicate);
        }
        Some((Self { ops, promises }, k))
    }

    pub(super) fn render(&self, name: &str, quota: Option<usize>) -> String {
        let n = quota.map_or_else(|| "k".into(), |k| k.to_string());
        let args = if quota.is_some() { "xs" } else { "k, xs" };
        let bound = if self.ops.contains(&Op::Frequencies) {
            "distinct-count"
        } else if self.ops.contains(&Op::Positive) {
            "positive-count"
        } else {
            "length"
        };
        let mut text = format!("requires input {bound} ≥ {n}\nensures result length = {n}");
        for p in &self.promises {
            text.push_str(&format!("\nensures result {p}"));
        }
        text.push_str(&format!("\n\n{name}({args}) ← xs"));
        for op in &self.ops {
            let stage = if matches!(op, Op::Take(_)) {
                format!("take({n})")
            } else {
                spelling(op)
            };
            text.push_str(&format!(" → {stage}"));
        }
        text
    }

    // Accept only the canonical exported template grammar. The probe is
    // for decoding; every actual specialization is checked independently.
    pub(super) fn read(source: &str) -> Result<Self, String> {
        let bad = "expected a single-quota helper template";
        // Templates that were saved before stages had brackets say `take k`.
        let src = source.trim().replace("take k", "take(k)");
        let name = src
            .lines()
            .last()
            .and_then(|s| s.split_once("(k, xs)"))
            .map(|p| p.0)
            .ok_or(bad)?;
        if !crate::parser::helper_name(name) {
            return Err(bad.into());
        }
        let probe = src
            .replace("(k, xs)", "(xs)")
            .replace("length ≥ k", "length ≥ 2")
            .replace("positive-count ≥ k", "positive-count ≥ 2")
            .replace("distinct-count ≥ k", "distinct-count ≥ 2")
            .replace("length = k", "length = 2")
            .replace("take(k)", "take(2)");
        let g = super::parse(&probe)?;
        let (t, _) = Self::abstract_graph(&g).ok_or(bad)?;
        if t.render(name, None) != src {
            return Err(bad.into());
        }
        Library::checked(name, &probe)?;
        Ok(t)
    }
}
