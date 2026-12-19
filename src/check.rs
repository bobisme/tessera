use crate::{Binary, Graph, Op, Ty, Value};
use std::fmt::Write;

impl Ty {
    fn label(self) -> &'static str {
        match self {
            Self::Vector => "Int[]",
            Self::Reals => "Real[]",
            Self::Counts => "OrderedCounts",
            Self::Int => "Int",
            Self::Real => "Real",
        }
    }

    fn vector(self) -> bool {
        matches!(self, Self::Vector | Self::Reals)
    }
}

impl Graph {
    pub fn requirements(&self) -> String {
        let fields = self
            .outputs
            .iter()
            .map(|(name, id)| format!("{name}: {}", self.ty(*id).label()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut report = format!("Types: Int[] → ⟨{fields}⟩\n");
        let mut guards = Vec::new();
        for (i, node) in self.nodes.iter().enumerate() {
            let src = node.source;
            let mut guard =
                |text: String| guards.push(format!("  line {}, %{}: {text}", node.line, i + 1));
            match node.op {
                Op::Take(k) if k > 0 => {
                    let what =
                        if src > 0 && matches!(self.nodes[src - 1].op, Op::KeysByCount { .. }) {
                            "distinct keys"
                        } else {
                            "elements"
                        };
                    guard(format!("length(%{src}) ≥ {k} ({what})"));
                }
                Op::Sum | Op::Product => guard(format!(
                    "{:?} of %{src} must stay within {}",
                    node.op,
                    if node.ty == Ty::Real {
                        "finite f64"
                    } else {
                        "i64"
                    }
                )),
                Op::Binary(op, rhs) => {
                    if src != rhs && self.ty(src).vector() && self.ty(rhs).vector() {
                        guard(format!("length(%{src}) = length(%{rhs})"));
                    }
                    if op == Binary::Div {
                        if rhs > 0 && self.nodes[rhs - 1].op == Op::Length && !self.ty(src).vector()
                        {
                            guard(format!(
                                "length(%{}) > 0 (division by length)",
                                self.nodes[rhs - 1].source
                            ));
                        } else {
                            guard(format!("each divisor used from %{rhs} must be nonzero"));
                        }
                    }
                    guard(format!(
                        "{op:?} must stay within {}",
                        if matches!(node.ty, Ty::Real | Ty::Reals) {
                            "finite f64"
                        } else {
                            "i64"
                        }
                    ));
                }
                _ => {}
            }
        }
        if guards.is_empty() {
            report.push_str("Runtime checks: none\n");
        } else {
            writeln!(report, "Runtime checks:\n{}", guards.join("\n")).unwrap();
        }
        report
    }

    pub fn has_ranking_claims(&self) -> bool {
        self.ranking_choices().iter().any(Option::is_some)
    }

    // Compare typed fields, including their order. A failure is observable, but
    // two failures have no output; source line numbers are not semantic results.
    fn observe(&self, xs: &[i64]) -> Result<Vec<(&str, Value)>, String> {
        let slots = self.execute(xs.to_vec(), false)?;
        let mut fields = Vec::new();
        for (name, id) in &self.outputs {
            fields.push((name.as_str(), slots[*id].clone()));
        }
        Ok(fields)
    }

    fn compare_input(&self, reference: &Graph, xs: &[i64]) -> Result<bool, String> {
        let before = reference.observe(xs);
        let after = self.observe(xs);
        if before.is_err() && after.is_err() {
            return Ok(false);
        }
        if before != after {
            return Err(format!(
                "Counterexample: {xs:?}\n  reference: {}\n  candidate: {}",
                display(before),
                display(after)
            ));
        }
        Ok(true)
    }

    pub fn compare(&self, reference: &Graph, sample: Option<&[i64]>) -> Result<String, String> {
        const KEYS: [i64; 4] = [2, 3, 5, 7];
        let mut tested = 0;
        let mut failed = 0;
        if let Some(xs) = sample {
            tested += 1;
            failed += usize::from(!self.compare_input(reference, xs)?);
        }
        for len in 0..=6 {
            for mut digits in 0..KEYS.len().pow(len) {
                let mut xs = vec![0; len as usize];
                for x in xs.iter_mut().rev() {
                    *x = KEYS[digits % KEYS.len()];
                    digits /= KEYS.len();
                }
                tested += 1;
                failed += usize::from(!self.compare_input(reference, &xs)?);
            }
        }
        if tested == failed {
            return Err(format!(
                "Comparison inconclusive: both programs failed on all {tested} cases."
            ));
        }
        Ok(format!(
            "Bounded comparison: no difference in {tested} cases ({failed} both failed); not a proof."
        ))
    }
}

fn display(result: Result<Vec<(&str, Value)>, String>) -> String {
    match result {
        Ok(fields) => format!(
            "⟨{}⟩",
            fields
                .iter()
                .map(|(name, value)| format!("{name}: {value:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Err(e) => format!("error: {e}"),
    }
}
