use super::{Compare, Math};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Interval {
    pub(super) low: i64,
    pub(super) high: i64,
}

impl Interval {
    pub(super) const FULL: Self = Self {
        low: i64::MIN,
        high: i64::MAX,
    };
    pub(super) const LENGTH: Self = Self {
        low: 0,
        high: i64::MAX,
    };

    pub(super) fn point(value: i64) -> Self {
        Self {
            low: value,
            high: value,
        }
    }

    fn representable(low: i128, high: i128) -> Option<Self> {
        Some(Self {
            low: low.try_into().ok()?,
            high: high.try_into().ok()?,
        })
    }

    pub(super) fn join(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }

    pub(super) fn widen(self, other: Self) -> Self {
        Self {
            low: if other.low < self.low {
                i64::MIN
            } else {
                self.low
            },
            high: if other.high > self.high {
                i64::MAX
            } else {
                self.high
            },
        }
    }

    pub(super) fn intersect(self, other: Self) -> Option<Self> {
        let low = self.low.max(other.low);
        let high = self.high.min(other.high);
        (low <= high).then_some(Self { low, high })
    }

    fn without(self, bound: i64) -> Option<Self> {
        match bound {
            value if value == self.low && value == self.high => None,
            value if value == self.low => Some(Self {
                low: self.low + 1,
                ..self
            }),
            value if value == self.high => Some(Self {
                high: self.high - 1,
                ..self
            }),
            _ => Some(self),
        }
    }

    pub(super) fn constrain(self, cmp: Compare, other: Self, taken: bool) -> Option<(Self, Self)> {
        use Compare::*;
        let cmp = if taken {
            cmp
        } else {
            match cmp {
                Eq => Ne,
                Ne => Eq,
                Lt => Ge,
                Le => Gt,
                Gt => Le,
                Ge => Lt,
            }
        };
        match cmp {
            Eq => self.intersect(other).map(|range| (range, range)),
            Ne => {
                let lhs = if other.low == other.high {
                    self.without(other.low)?
                } else {
                    self
                };
                let rhs = if self.low == self.high {
                    other.without(self.low)?
                } else {
                    other
                };
                Some((lhs, rhs))
            }
            Lt | Le => {
                let delta = i64::from(cmp == Lt);
                let lhs = self.intersect(Self {
                    low: i64::MIN,
                    high: other.high.checked_sub(delta)?,
                })?;
                let rhs = other.intersect(Self {
                    low: self.low.checked_add(delta)?,
                    high: i64::MAX,
                })?;
                Some((lhs, rhs))
            }
            Gt | Ge => other
                .constrain(if cmp == Gt { Lt } else { Le }, self, true)
                .map(|(rhs, lhs)| (lhs, rhs)),
        }
    }

    pub(super) fn arithmetic(self, op: Math, other: Self) -> Option<Self> {
        let (a, b) = (i128::from(self.low), i128::from(self.high));
        let (c, d) = (i128::from(other.low), i128::from(other.high));
        match op {
            Math::Add => Self::representable(a + c, b + d),
            Math::Sub => Self::representable(a - d, b - c),
            Math::Mul => {
                let products = [a * c, a * d, b * c, b * d];
                Self::representable(*products.iter().min()?, *products.iter().max()?)
            }
            Math::Div => None,
        }
    }

    /// The bits that are set in both. A number that is not negative has no bit set
    /// that the result cannot have, so the result is at most that number and not
    /// negative either. `verification/bit-range` proves it for all words.
    pub(super) fn bit_and(self, other: Self) -> Self {
        let high = match (self.low >= 0, other.low >= 0) {
            (true, true) => self.high.min(other.high),
            (true, false) => self.high,
            (false, true) => other.high,
            (false, false) => return Self::FULL,
        };
        Self { low: 0, high }
    }

    pub(super) fn prefixes(self, term: Self, iterations: i64) -> Option<Self> {
        debug_assert!(iterations >= 0);
        let n = i128::from(iterations);
        Self::representable(
            i128::from(self.low) + n * i128::from(term.low.min(0)),
            i128::from(self.high) + n * i128::from(term.high.max(0)),
        )
    }
}

impl std::fmt::Display for Interval {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}, {}]", self.low, self.high)
    }
}
