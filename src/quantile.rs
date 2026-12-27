//! Order statistics from cardinality constraints. Bounds count occurrences,
//! so no assumption about distinct keys or an ordering of the input is needed.
use crate::{
    Graph, Op, Specification, Synthesis,
    contract::{Clause, Predicate},
    refinement::{Alternative, Question, Report},
};
use std::{collections::BTreeMap, fmt};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) struct Rank {
    pub p: usize,
    pub q: usize,
    pub upper: bool,
}

impl Rank {
    pub fn new(p: usize, q: usize, upper: bool) -> Result<Self, String> {
        if p == 0 || p >= q || q > 9 {
            return Err("expected a rank fraction 0 < p < q ≤ 9".into());
        }
        Ok(Self { p, q, upper })
    }
    pub fn tag(self) -> u8 {
        (16 + 2 * (self.p * 10 + self.q) + usize::from(self.upper)) as u8
    }
    /// The place of the result among the sorted items.
    pub fn index(self, len: usize) -> Option<usize> {
        let last = (self.p as u128 * len as u128).checked_sub(u128::from(!self.upper))?;
        (len > 0).then_some((last / self.q as u128) as usize)
    }
    pub fn select(self, xs: &[i64], fast: bool) -> Result<i64, String> {
        let k = self.index(xs.len());
        let k = k.ok_or("rank selection requires nonempty input")?;
        let mut work = xs.to_vec();
        if fast {
            Ok(*work.select_nth_unstable(k).1)
        } else {
            work.sort();
            Ok(work[k])
        }
    }
}
impl fmt::Display for Rank {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "selectRank({}/{}, {})",
            self.p,
            self.q,
            if self.upper { "upper" } else { "lower" }
        )
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Property {
    Member,
    Bound {
        above: bool,
        p: usize,
        q: usize,
        strict: bool,
    },
}
use Property::*;

impl fmt::Display for Property {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Member => write!(f, "result ∈ input"),
            Bound {
                above,
                p,
                q,
                strict,
            } => write!(
                f,
                "{q} × count(input {} result) {} {p} × length(input)",
                if *above { ">" } else { "<" },
                if *strict { "<" } else { "≤" }
            ),
        }
    }
}
impl Property {
    pub fn accepts<N: Ord>(self, xs: &[N], y: &N) -> bool {
        match self {
            Member => xs.contains(y),
            Bound {
                above,
                p,
                q,
                strict,
            } => {
                let n = xs
                    .iter()
                    .filter(|&x| if above { x > y } else { x < y })
                    .count();
                n as u128 * q as u128 + u128::from(strict) <= p as u128 * xs.len() as u128
            }
        }
    }
    fn implied(self, r: Rank) -> bool {
        match self {
            Member => true,
            Bound {
                above,
                p,
                q,
                strict,
            } => {
                let numerator = if above { r.q - r.p } else { r.p };
                numerator * q == p * r.q && (!strict || above == r.upper)
            }
        }
    }
}

pub fn present(source: &str) -> bool {
    source.lines().take_while(|s| !s.contains('←')).any(|s| {
        s.trim_start().starts_with("ensures") && (s.contains("count(input") || s.contains('∈'))
    })
}
pub fn property(text: &str) -> Result<Option<Property>, String> {
    if !present(text) {
        return Ok(None);
    }
    let words = text.split_whitespace().collect::<Vec<_>>();
    let (q, side, strict, p) = match words.as_slice() {
        ["ensures", "result", "∈", "input"] => return Ok(Some(Member)),
        [
            "ensures",
            q,
            "×",
            "count(input",
            side,
            "result)",
            cmp,
            p,
            "×",
            "length(input)",
        ] if *cmp == "≤" || *cmp == "<" => (*q, *side, *cmp == "<", *p),
        [
            "ensures",
            "count(input",
            side,
            "result)",
            "≤",
            "length(input)",
            "÷",
            q,
        ] => (*q, *side, false, "1"),
        _ => return Err(format!("unsupported rank property: {text}")),
    };
    let number =
        |n: &str| crate::source::natural(n).map_err(|_| format!("invalid rank coefficient {n}"));
    let (p, q) = (number(p)?, number(q)?);
    Rank::new(p, q, false)?;
    let above = match side {
        ">" => true,
        "<" => false,
        _ => return Err("expected < or > inside count".into()),
    };
    Ok(Some(Bound {
        above,
        p,
        q,
        strict,
    }))
}

// A sorted position k has at most k smaller and n-1-k larger elements.
// Distinct inputs attain both bounds. Complementary fractions leave one
// position except when p*n is divisible by q, where strictness breaks ties.
struct Bounds {
    p: usize,
    q: usize,
    strict: [bool; 2],
}
impl Bounds {
    fn read(g: &Graph) -> Result<Self, String> {
        if !g.helper_contracts.is_empty() || g.outputs.len() != 1 || g.outputs[0].0 != "result" {
            return Err("expected a single result with entry properties".into());
        }
        let mut member = false;
        let mut nonempty = false;
        let mut fractions = [None; 2];
        let mut strict = [false; 2];
        for c in &g.contracts {
            match (&c.output, c.predicate) {
                (None, Predicate::AtLeast(1)) => nonempty = true,
                (Some(_), Predicate::Rank(Member)) => member = true,
                (
                    Some(_),
                    Predicate::Rank(Bound {
                        above,
                        p,
                        q,
                        strict: s,
                    }),
                ) => {
                    let i = usize::from(above);
                    if fractions[i].is_some_and(|(a, b)| a * q != p * b) {
                        return Err("incompatible same-side rank bounds".into());
                    }
                    fractions[i] = Some((p, q));
                    strict[i] |= s;
                }
                _ => return Err(format!("unsupported rank clause: {}", c.text)),
            }
        }
        if !nonempty || !member {
            return Err("declare requires input nonempty and ensures result ∈ input".into());
        }
        let [Some((p, q)), Some((a, b))] = fractions else {
            return Err("both rank bounds are required".into());
        };
        if p * b + a * q != q * b {
            return Err("expected complementary rank bounds".into());
        }
        Ok(Self { p, q, strict })
    }
    fn verdict(&self) -> Specification {
        let input = (0..self.q as i64).collect();
        match self.strict {
            [true, true] => Specification::NoOutput {
                input,
                reason: "Both strict bounds exclude the boundary ranks.",
            },
            [false, false] => Specification::Ambiguous {
                input,
                first: vec![self.p as i64 - 1],
                second: vec![self.p as i64],
            },
            _ => Specification::Complete(
                "Membership and complementary rank bounds with one strict side determine a unique value.",
            ),
        }
    }
    fn goal(&self) -> Result<Rank, String> {
        match self.verdict() {
            Specification::Complete(_) => Rank::new(self.p, self.q, self.strict[1]),
            Specification::Ambiguous { .. } => {
                Err("ambiguous rank: use refine or program to resolve the boundary".into())
            }
            _ => Err("inconsistent strict rank bounds".into()),
        }
    }
}

impl Graph {
    pub fn is_quantile(&self) -> bool {
        self.contracts
            .iter()
            .any(|c| matches!(c.predicate, Predicate::Rank(_)))
    }
    pub(crate) fn rank_goal(&self) -> Result<Rank, String> {
        Bounds::read(self)?.goal()
    }
    pub(crate) fn matches_rank(&self, c: &Clause) -> bool {
        let Predicate::Rank(prop) = c.predicate else {
            return false;
        };
        c.slot > 0
            && self.nodes[c.slot - 1].source == 0
            && matches!(self.nodes[c.slot-1].op,Op::SelectRank(r) if prop.implied(r))
    }
}

pub(crate) fn interface(header: &str) -> Result<Graph, String> {
    if header.contains('←') {
        return Err("expected a standalone rank specification".into());
    }
    let mut g = Graph::default();
    let slot = g.push(0, Op::Length, 1)?;
    g.outputs.push(("result".into(), slot));
    for (i, line) in header.lines().enumerate() {
        if !line.trim().is_empty() {
            g.add_clause(i + 1, line)?;
        }
    }
    Ok(g)
}
pub fn classify(source: &str) -> Result<Specification, String> {
    let g = if source.contains('←') {
        crate::parse(source)?
    } else {
        interface(source)?
    };
    Ok(Bounds::read(&g)?.verdict())
}
pub fn synthesize(header: &str) -> Result<Synthesis, String> {
    let g = interface(header)?;
    let bounds = Bounds::read(&g)?;
    let rank = bounds.goal()?;
    let Specification::Complete(reason) = bounds.verdict() else {
        unreachable!()
    };
    let source = format!("{}\n\nf(xs) ← xs → {rank}", header.trim_end());
    let graph = crate::parse(&source)?;
    graph.preserve(&g)?;
    if graph.analyze().safety != crate::Safety::Safe {
        return Err("unverified rank candidate".into());
    }
    Ok(Synthesis {
        source,
        graph,
        reason,
        candidates: 1,
        helpers: vec![],
        search: Default::default(),
    })
}
pub fn validate(header: &str, xs: &[i64], ys: &[i64]) -> Result<(), String> {
    let [y] = ys else {
        return Err("expected one scalar answer in a singleton array".into());
    };
    let g = interface(header)?;
    g.admit(xs)?;
    for c in g.contracts {
        if let Predicate::Rank(prop) = c.predicate
            && !prop.accepts(xs, y)
        {
            return Err(format!("answer violates {}", c.text));
        }
    }
    Ok(())
}
pub fn refine(header: &str, examples: &[(Vec<i64>, Vec<i64>)]) -> Result<Report, String> {
    let bounds = Bounds::read(&interface(header)?)?;
    let mut seen = BTreeMap::new();
    for (xs, ys) in examples {
        validate(header, xs, ys)?;
        if seen.insert(xs, ys).is_some_and(|prev| prev != ys) {
            return Err("conflicting rank examples".into());
        }
    }
    let mut report = Report {
        original: bounds.verdict(),
        generated: 0,
        alternatives: vec![],
        question: None,
        tested: 0,
    };
    if let Specification::Ambiguous { input, .. } = &report.original {
        let mut answers = BTreeMap::<Vec<i64>, Vec<usize>>::new();
        for above in [false, true] {
            let bound = Bound {
                above,
                p: if above { bounds.q - bounds.p } else { bounds.p },
                q: bounds.q,
                strict: true,
            };
            let clause = format!("ensures {bound}");
            let spec = format!("{}\n{clause}", header.trim_end());
            let program = synthesize(&spec)?;
            report.generated += 1;
            if examples.iter().any(|(x, y)| !bound.accepts(x, &y[0])) {
                continue;
            }
            let y = program.graph.rank_goal()?.select(input, true)?;
            answers
                .entry(vec![y])
                .or_default()
                .push(report.alternatives.len());
            report.alternatives.push(Alternative {
                additions: vec![clause],
                spec,
                program,
            });
        }
        if answers.len() > 1 {
            report.tested = 1;
            report.question = Some(Question {
                input: input.clone(),
                answers,
            });
        }
    }
    Ok(report)
}
