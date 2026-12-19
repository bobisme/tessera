use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Stage {
    // Index in the multidimensional program's operation table.
    Array(usize),
    Lag(usize),
    Window(usize),
    Row(usize),
    Scan,
}
use Stage::*;
// A fixed scale bounds every output and partial sum by scale * input_max.
// The inclusive scan uses the runtime input length instead.
pub(crate) struct Law {
    pub name: &'static str,
    pub width: Option<usize>,
    pub scale: Option<usize>,
    pub cost: u128,
    pub shape: &'static str,
    pub state: &'static str,
    pub failure: &'static str,
}
impl Stage {
    pub fn law(self) -> Law {
        let (name, width, scale, cost, shape, state, failure) = match self {
            Array(i) => (
                "array",
                Some(i),
                None,
                0,
                "ranked",
                "array plan",
                "shape or arithmetic",
            ),
            Lag(k) => (
                "lagDiff",
                Some(k),
                Some(2),
                1,
                "max(n-k,0)",
                "two endpoints",
                "subtraction",
            ),
            Window(k) => (
                "windowSum",
                Some(k),
                Some(k),
                4 + k as u128,
                "max(n-k+1,0)",
                "subtract outgoing, add incoming",
                "ordered window sum",
            ),
            Row(k) => (
                "rowSum",
                Some(k),
                Some(k),
                3,
                "floor(n/k)",
                "reset each row",
                "ordered row sum",
            ),
            Scan => ("scanSum", None, None, 3, "n", "carry prefix", "prefix sum"),
        };
        Law {
            name,
            width,
            scale,
            cost,
            shape,
            state,
            failure,
        }
    }
    pub fn parse(name: &str, k: usize) -> Option<Self> {
        [Lag(k), Window(k), Row(k), Scan]
            .into_iter()
            .find(|s| s.law().name == name)
    }
    pub fn label(self) -> String {
        let law = self.law();
        if let Some(k) = law.width {
            format!("{} {k}", law.name)
        } else {
            law.name.into()
        }
    }
    pub fn direct(self, x: &[i64]) -> Result<Vec<i64>, String> {
        let sum = |r: &[i64]| r.iter().copied().try_fold(0i64, i64::checked_add);
        let answer: Option<Vec<_>> = match self {
            Array(_) => return Err("array operation requires its shape plan".into()),
            Lag(k) => x
                .iter()
                .skip(k)
                .zip(x)
                .map(|(&b, &a)| b.checked_sub(a))
                .collect(),
            Window(k) => x.windows(k).map(sum).collect(),
            Row(k) => x.chunks_exact(k).map(sum).collect(),
            Scan => {
                let mut s = 0i64;
                x.iter()
                    .map(|&v| {
                        s = s.checked_add(v)?;
                        Some(s)
                    })
                    .collect()
            }
        };
        answer.ok_or_else(|| format!("{} overflow (i64)", self.label()))
    }
}

// Pointwise laws are shared by prefix tables, live deltas and stream lowering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Feature {
    Positive,
    Sign,
    Abs,
}
impl Feature {
    pub fn of(op: &Op) -> Option<Self> {
        match op {
            Op::Positive => Some(Self::Positive),
            Op::Sign => Some(Self::Sign),
            Op::Abs => Some(Self::Abs),
            _ => None,
        }
    }
    pub fn apply(self, x: i64) -> Option<i64> {
        match self {
            Self::Positive => (x > 0).then_some(x),
            Self::Sign => Some(x.signum()),
            Self::Abs => x.checked_abs(),
        }
    }
}
impl Program {
    pub(super) fn features(&self, mut src: usize) -> Option<Vec<Feature>> {
        let mut steps = Vec::new();
        while src != 0 {
            let node = &self.graph.nodes[src - 1];
            steps.push(Feature::of(&node.op)?);
            src = node.source;
        }
        steps.reverse();
        Some(steps)
    }
}
