use super::{Graph, Predicate, SearchStats, Synthesis};
use crate::{
    Op,
    contract::{Clause, Metric},
    numeric::Binary,
};
use std::fmt::Write;

type ReportGoals<'a> = (usize, Vec<(&'a str, Metric)>);

pub fn report_header(header: &str) -> bool {
    super::equations::present(header)
        || header.lines().any(|l| {
            matches!(l.split_whitespace().collect::<Vec<_>>().as_slice(),
        ["ensures",_,word,"input"] if Metric::parse(word).is_some())
        })
}

impl Graph {
    pub fn is_report(&self) -> bool {
        self.contracts
            .iter()
            .any(|c| matches!(c.predicate, Predicate::Reduction(_)))
    }

    pub(crate) fn report_goals(&self) -> Result<ReportGoals<'_>, String> {
        if !self.helper_contracts.is_empty() || self.outputs.len() > 16 || self.nodes.len() > 32 {
            return Err("report requires primitive operations, ≤16 outputs and ≤32 nodes".into());
        }
        let mut min = 0;
        for c in &self.contracts {
            match (&c.output, c.predicate) {
                (None, Predicate::AtLeast(k)) => min = min.max(k),
                (Some(_), Predicate::Reduction(_)) => {}
                _ => return Err(format!("unsupported report clause: {}", c.text)),
            }
        }
        let mut goals = vec![];
        for (name, _) in &self.outputs {
            let mut clauses = self
                .contracts
                .iter()
                .filter(|c| c.output.as_ref() == Some(name));
            let Some(Predicate::Reduction(metric)) = clauses.next().map(|c| c.predicate) else {
                return Err(format!("missing formula for {name}"));
            };
            if clauses.next().is_some() {
                return Err(format!("multiple formulas for {name}"));
            }
            if min == 0 && matches!(metric, Metric::Mean | Metric::Variance) {
                return Err(format!("{name} requires an explicit nonempty input bound"));
            }
            goals.push((name.as_str(), metric));
        }
        Ok((min, goals))
    }

    pub(crate) fn matches_reduction(&self, c: &Clause) -> bool {
        let Predicate::Reduction(metric) = c.predicate else {
            return false;
        };
        let unary = |id: usize, op: Op| {
            id.checked_sub(1).and_then(|i| {
                let n = &self.nodes[i];
                (n.op == op).then_some(n.source)
            })
        };
        let binary = |id: usize, b| {
            id.checked_sub(1).and_then(|i| {
                let n = &self.nodes[i];
                match n.op {
                    Op::Binary(op, r) if op == b => Some((n.source, r)),
                    _ => None,
                }
            })
        };
        let ratio = |id| {
            binary(id, Binary::Div).and_then(|(s, n)| {
                (unary(n, Op::Length) == Some(0))
                    .then(|| unary(s, Op::Sum))
                    .flatten()
            })
        };
        match metric {
            Metric::Count => unary(c.slot, Op::Length) == Some(0),
            Metric::Sum => unary(c.slot, Op::Sum) == Some(0),
            Metric::Distance => {
                c.slot > 0
                    && self.nodes[c.slot - 1].source == 0
                    && matches!(&self.nodes[c.slot-1].op,Op::Indexed(p) if p.is_distance())
            }
            Metric::Product => unary(c.slot, Op::Product) == Some(0),
            Metric::Energy => {
                unary(c.slot, Op::Sum).and_then(|id| binary(id, Binary::Mul)) == Some((0, 0))
            }
            Metric::Mean => ratio(c.slot) == Some(0),
            Metric::Variance => ratio(c.slot)
                .and_then(|id| binary(id, Binary::Mul))
                .is_some_and(|(a, b)| {
                    [a, b].iter().all(
                        |&id| matches!(binary(id,Binary::Sub),Some((x,m)) if unary(x,Op::ToF64)==Some(0) && ratio(m)==Some(0)),
                    )
                }),
        }
    }
}

pub(super) fn synthesize(header: &str) -> Result<Synthesis, String> {
    if header.contains('←') {
        return Err("expected a standalone report header".into());
    }
    let mut source = format!("{}\n\nf(xs) ←\n", header.trim_end());
    let mut fields = vec![];
    let normalized = super::equations(header)?;
    for l in normalized.as_deref().unwrap_or(header).lines() {
        let words = l.split_whitespace().collect::<Vec<_>>();
        if words.is_empty() || words[0] == "requires" {
            continue;
        }
        let ["ensures", name, word, "input"] = words.as_slice() else {
            return Err(format!("expected one scalar formula: {l}"));
        };
        if !crate::source::identifier(name) {
            return Err(format!("invalid report field: {name}"));
        }
        let i = fields.len();
        if i >= 16 {
            return Err("report exceeds 16 fields".into());
        }
        let expr = match Metric::parse(word).ok_or_else(|| format!("unknown formula: {word}"))? {
            Metric::Count => "length xs".into(),
            Metric::Sum => "sum xs".into(),
            Metric::Product => "product xs".into(),
            Metric::Energy => "sum (xs²)".into(),
            Metric::Distance => "∑i,j (xs[i] - xs[j])²".into(),
            Metric::Mean => "sum xs ÷ length xs".into(),
            Metric::Variance => {
                writeln!(source, "  m{i} ← sum xs ÷ length xs").unwrap();
                format!("sum ((map(toF64, xs) - m{i})²) ÷ length xs")
            }
        };
        fields.push(format!("{name}: {expr}"));
    }
    writeln!(source, "  ⟨ {} ⟩", fields.join(" ∥ ")).unwrap();
    let graph = checked(&source)?;
    Ok(Synthesis {
        source,
        graph,
        reason: "Checked scalar formulas determine the report or arithmetic failure.",
        candidates: 1,
        helpers: vec![],
        search: SearchStats::default(),
    })
}

fn checked(source: &str) -> Result<Graph, String> {
    let graph = crate::parse(source)?;
    graph.report_goals()?;
    if graph.analyze().unresolved != 0 {
        return Err("report formula not inferred".into());
    }
    Ok(graph)
}

impl Synthesis {
    /// Return the value itself where a report has `result` as its only field.
    /// Other programs are unchanged.
    pub(crate) fn unwrap_report(mut self) -> Result<Self, String> {
        let body = self.source.trim_end();
        let (start, last) = body.rsplit_once('\n').unwrap_or(("", body));
        if self.graph.is_report()
            && self.graph.outputs.len() == 1
            && let Some(value) = last
                .trim_start()
                .strip_prefix("⟨ result: ")
                .and_then(|value| value.strip_suffix(" ⟩"))
        {
            self.source = format!("{start}\n  {value}\n");
            self.graph = checked(&self.source)?;
        }
        Ok(self)
    }
}
