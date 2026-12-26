use super::*;
use std::collections::VecDeque;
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
            Window(k) => window_sums(x, k),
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

/// The sum of each window of `k` cells, or `None` if any partial sum of one,
/// adding its cells in order, does not fit. Linear in the input.
fn window_sums(x: &[i64], k: usize) -> Option<Vec<i64>> {
    if x.len() < k {
        return Some(vec![]);
    }
    let largest = x.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    if u128::from(largest) * k as u128 <= i64::MAX as u128 {
        // No partial sum can leave 64 bits, so one sum moves along.
        let mut sum = x[..k].iter().sum::<i64>();
        let mut sums = Vec::with_capacity(x.len() - k + 1);
        sums.push(sum);
        for (old, new) in x.iter().zip(&x[k..]) {
            sum = sum - old + new;
            sums.push(sum);
        }
        return Some(sums);
    }
    // A partial sum is the distance of two prefix sums. So keep the greatest
    // and the least prefix inside the window: those that a later one beats
    // are never needed again.
    let mut greatest = VecDeque::new();
    let mut least = VecDeque::new();
    let (mut start, mut end) = (0i128, 0i128);
    let mut sums = Vec::with_capacity(x.len() - k + 1);
    for (at, &new) in x.iter().enumerate() {
        end += i128::from(new);
        while greatest
            .pop_back_if(|&mut (_, prefix)| prefix <= end)
            .is_some()
        {}
        while least
            .pop_back_if(|&mut (_, prefix)| prefix >= end)
            .is_some()
        {}
        greatest.push_back((at, end));
        least.push_back((at, end));
        let Some(first) = (at + 1).checked_sub(k) else {
            continue;
        };
        while greatest.pop_front_if(|&mut (at, _)| at < first).is_some() {}
        while least.pop_front_if(|&mut (at, _)| at < first).is_some() {}
        i64::try_from(greatest[0].1 - start).ok()?;
        i64::try_from(least[0].1 - start).ok()?;
        sums.push(i64::try_from(end - start).ok()?);
        start += i128::from(x[first]);
    }
    Some(sums)
}

#[cfg(test)]
mod tests {
    use super::window_sums;

    #[test]
    fn windows_match_adding_every_cell() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut seen = [0; 2];
        for _ in 0..20_000 {
            let bits = next() % 64;
            let x: Vec<i64> = (0..next() % 12)
                .map(|_| match next() % 16 {
                    0 => i64::MIN,
                    1 => i64::MAX,
                    _ => next() as i64 >> bits,
                })
                .collect();
            let k = 1 + (next() % 13) as usize;
            let sum = |window: &[i64]| window.iter().try_fold(0i64, |s, &v| s.checked_add(v));
            let expected: Option<Vec<_>> = x.windows(k).map(sum).collect();
            seen[usize::from(expected.is_none())] += 1;
            assert_eq!(window_sums(&x, k), expected, "{k}: {x:?}");
        }
        assert!(seen.iter().all(|&count| count > 2000), "{seen:?}");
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
