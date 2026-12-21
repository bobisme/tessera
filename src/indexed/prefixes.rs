//! Discover prefix formulas from the values of a pair cost.
//!
//! The search knows cuts `y < a*x + b`, integer polynomials and prefix
//! sums. It has no notion of distance. A result is a conjecture until the
//! exported Lean proof accepts it against a separate `PairCost`.
use super::InteractionLaw;
use std::collections::BTreeMap;
mod cost;
mod solve;
pub use cost::PairCost;

const ROWS: i64 = 5;
const MAX_PIECES: usize = 8;

/// Integer polynomial, constant term first.
type Poly = Vec<i128>;

fn eval(p: &[i128], v: i128) -> Option<i128> {
    p.iter()
        .rev()
        .try_fold(0i128, |acc, &c| acc.checked_mul(v)?.checked_add(c))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece {
    /// Applies while y < a*x + b, after all earlier cuts have failed.
    cut: Option<(i64, i64)>,
    /// (factor in x, index of the statistic in y)
    terms: Vec<(Poly, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefixLaw {
    pieces: Vec<Piece>,
    statistics: Vec<Poly>,
}

#[derive(Debug)]
pub struct PrefixSearch {
    /// Distinct pairs whose cost was read.
    pub observations: usize,
    /// Largest |y| tried on the dense rows.
    pub window: i64,
    pub law: Option<PrefixLaw>,
    /// A distant pair that refuted the last candidate.
    pub witness: Option<(i64, i64)>,
}

struct Reader<F> {
    read: F,
    seen: BTreeMap<(i64, i64), i128>,
}

impl<F: FnMut(i64, i64) -> Result<i64, String>> Reader<F> {
    fn get(&mut self, x: i64, y: i64) -> Result<i128, String> {
        if let Some(&v) = self.seen.get(&(x, y)) {
            return Ok(v);
        }
        let v = i128::from((self.read)(x, y)?);
        self.seen.insert((x, y), v);
        Ok(v)
    }
}

/// Starts of the longest runs, left to right, whose values follow a
/// polynomial of the given degree. None if there are too many.
fn runs(values: &[i128], degree: usize) -> Option<Vec<usize>> {
    let mut starts = vec![0];
    for i in 1..values.len() {
        let start = *starts.last().unwrap();
        if i - start > degree {
            // The next forward difference vanishes on a polynomial.
            let mut w = values[i - degree - 1..=i].to_vec();
            while w.len() > 1 {
                w = w
                    .windows(2)
                    .map(|p| p[1].checked_sub(p[0]))
                    .collect::<Option<_>>()?;
            }
            if w[0] != 0 {
                if starts.len() == MAX_PIECES {
                    return None;
                }
                starts.push(i);
            }
        }
    }
    Some(starts)
}

/// For each cut and row, every position where the change may happen.
/// Neighbouring polynomials often agree at a few points around it. They
/// may also agree along a whole row, as x*|y| does at x = 0, so locate
/// cuts on the rows with the most pieces. Fitting still checks the rest.
fn breaks(rows: &[(i64, Vec<i128>)], window: i64, degree: usize) -> Option<Vec<Vec<[i64; 3]>>> {
    let mut found = Vec::new();
    for (x, values) in rows {
        let late = runs(values, degree)?;
        let reversed: Vec<_> = values.iter().rev().copied().collect();
        let mut early = runs(&reversed, degree)?;
        early.reverse();
        // Both greedy covers use the fewest possible runs.
        debug_assert_eq!(late.len(), early.len());
        let row: Vec<_> = (0..late.len() - 1)
            .map(|i| {
                let lo = (values.len() - early[i]) as i64 - window;
                [*x, lo, late[i + 1] as i64 - window]
            })
            .collect();
        found.push(row);
    }
    let most = found.iter().map(Vec::len).max()?;
    found.retain(|row| row.len() == most);
    if found.len() * 2 <= rows.len() {
        return None;
    }
    Some(
        (0..most)
            .map(|i| found.iter().map(|row| row[i]).collect())
            .collect(),
    )
}

/// Integer lines through one allowed position in every row.
fn lines(ranges: &[[i64; 3]]) -> Vec<(i64, i64)> {
    for a in [0, 1, -1, 2, -2, 3, -3] {
        let lo = ranges.iter().map(|r| r[1] - a * r[0]).max().unwrap();
        let hi = ranges.iter().map(|r| r[2] - a * r[0]).min().unwrap();
        if lo <= hi {
            return vec![(a, 0.clamp(lo, hi)), (a, lo), (a, hi)];
        }
    }
    vec![]
}

impl PrefixLaw {
    fn fit(rows: &[(i64, Vec<i128>)], window: i64, degree: usize) -> Option<Self> {
        let options: Vec<_> = breaks(rows, window, degree)?
            .iter()
            .map(|r| lines(r))
            .collect();
        if options.iter().any(Vec::is_empty) {
            return None;
        }
        (0..3).find_map(|choice| {
            let cuts: Vec<_> = options.iter().map(|o| o[choice]).collect();
            Self::fit_cuts(rows, window, degree, &cuts)
        })
    }

    fn fit_cuts(
        rows: &[(i64, Vec<i128>)],
        window: i64,
        degree: usize,
        cuts: &[(i64, i64)],
    ) -> Option<Self> {
        let mut samples = vec![Vec::new(); cuts.len() + 1];
        for (x, values) in rows {
            for (i, &v) in values.iter().enumerate() {
                let y = i as i64 - window;
                let piece = cuts.iter().take_while(|(a, b)| y >= a * x + b).count();
                samples[piece].push((*x, y, v));
            }
        }
        let mut law = PrefixLaw {
            pieces: vec![],
            statistics: vec![],
        };
        for (i, points) in samples.iter().enumerate() {
            let coefficients = (0..=4).find_map(|dx| solve::fit(points, dx, degree))?;
            let mut terms = Vec::new();
            for (left, stat) in solve::factor(coefficients)? {
                let known = law.statistics.iter().position(|s| *s == stat);
                let index = known.unwrap_or_else(|| {
                    law.statistics.push(stat);
                    law.statistics.len() - 1
                });
                terms.push((left, index));
            }
            law.pieces.push(Piece {
                cut: cuts.get(i).copied(),
                terms,
            });
        }
        Some(law)
    }

    /// Read costs on a few complete rows, then test each candidate at
    /// distant pairs. At the first window with a surviving candidate, keep
    /// the one with the fewest pieces and statistics.
    pub fn discover(
        read: impl FnMut(i64, i64) -> Result<i64, String>,
    ) -> Result<PrefixSearch, String> {
        let mut reader = Reader {
            read,
            seen: BTreeMap::new(),
        };
        let mut witness = None;
        for window in [16, 64, 256] {
            let mut rows = Vec::new();
            for x in -ROWS..=ROWS {
                let values: Result<_, _> = (-window..=window).map(|y| reader.get(x, y)).collect();
                rows.push((x, values?));
            }
            let mut best: Option<Self> = None;
            for degree in 0..=3 {
                let Some(law) = Self::fit(&rows, window, degree) else {
                    continue;
                };
                if let Some(pair) = law.challenge(&mut reader)? {
                    witness = Some(pair);
                } else if best.as_ref().is_none_or(|b| law.size() < b.size()) {
                    best = Some(law);
                }
            }
            if best.is_some() {
                return Ok(PrefixSearch {
                    observations: reader.seen.len(),
                    window,
                    law: best,
                    witness: None,
                });
            }
        }
        Ok(PrefixSearch {
            observations: reader.seen.len(),
            window: 256,
            law: None,
            witness,
        })
    }

    fn size(&self) -> usize {
        self.pieces.len() + self.statistics.len()
    }

    fn challenge<F: FnMut(i64, i64) -> Result<i64, String>>(
        &self,
        reader: &mut Reader<F>,
    ) -> Result<Option<(i64, i64)>, String> {
        let mut points = Vec::new();
        for x in [-701, -97, -11, 13, 101, 809] {
            points.extend([-907, -89, -23, 19, 83, 911].map(|y| (x, y)));
            for (a, b) in self.pieces.iter().filter_map(|p| p.cut) {
                points.extend([-2, -1, 0, 1].map(|d| (x, a * x + b + d)));
            }
        }
        for (x, y) in points {
            if self.value(x, y) != Some(reader.get(x, y)?) {
                return Ok(Some((x, y)));
            }
        }
        Ok(None)
    }

    /// Cost predicted for one pair.
    pub fn value(&self, x: i64, y: i64) -> Option<i128> {
        let (x, y) = (i128::from(x), i128::from(y));
        let piece = self
            .pieces
            .iter()
            .find(|p| {
                p.cut
                    .is_none_or(|(a, b)| y < i128::from(a) * x + i128::from(b))
            })
            .unwrap();
        piece.terms.iter().try_fold(0i128, |sum, (left, s)| {
            sum.checked_add(eval(left, x)?.checked_mul(eval(&self.statistics[*s], y)?)?)
        })
    }

    /// Prefix sums needed, as polynomials in y with constant term first.
    pub fn statistics(&self) -> &[Vec<i128>] {
        &self.statistics
    }

    /// Integer (a, b) for each cut y < a*x + b, in order.
    pub fn cuts(&self) -> Vec<(i64, i64)> {
        self.pieces.iter().filter_map(|p| p.cut).collect()
    }

    /// Move one cut. Used to check that Lean refuses a wrong partition.
    pub fn with_cut(mut self, index: usize, cut: (i64, i64)) -> Self {
        self.pieces[index].cut = Some(cut);
        self
    }

    /// For each x, the sum of cost(x, y) over every y, including x itself.
    /// O(n log n + pn) time for p pieces of bounded degree. None on overflow.
    pub fn rows(&self, xs: &[i64]) -> Option<Vec<i128>> {
        let mut order: Vec<_> = (0..xs.len()).collect();
        order.sort_unstable_by_key(|&i| xs[i]);
        let sorted: Vec<_> = order.iter().map(|&i| i128::from(xs[i])).collect();
        let mut prefix = Vec::with_capacity(self.statistics.len());
        for stat in &self.statistics {
            let mut sums = Vec::with_capacity(sorted.len() + 1);
            let mut sum = 0i128;
            sums.push(0);
            for &y in &sorted {
                sum = sum.checked_add(eval(stat, y)?)?;
                sums.push(sum);
            }
            prefix.push(sums);
        }
        // Each cut is monotone in x, so its position moves one way.
        let mut positions = vec![0usize; self.pieces.len()];
        let mut result = vec![0i128; xs.len()];
        for (&i, &x) in order.iter().zip(&sorted) {
            let mut start = 0;
            for (piece, k) in self.pieces.iter().zip(&mut positions) {
                let end = match piece.cut {
                    None => sorted.len(),
                    Some((a, b)) => {
                        let cut = i128::from(a) * x + i128::from(b);
                        while *k < sorted.len() && sorted[*k] < cut {
                            *k += 1;
                        }
                        while *k > 0 && sorted[*k - 1] >= cut {
                            *k -= 1;
                        }
                        start.max(*k)
                    }
                };
                for (left, s) in &piece.terms {
                    let sum = prefix[*s][end].checked_sub(prefix[*s][start])?;
                    result[i] = result[i].checked_add(eval(left, x)?.checked_mul(sum)?)?;
                }
                start = end;
            }
        }
        Some(result)
    }

    /// Change in an approved array score when each value is inserted into
    /// the others. Requires the explicit law; pair values cannot imply it.
    pub fn contributions(&self, law: InteractionLaw, xs: &[i64]) -> Option<Vec<i128>> {
        if matches!(law, InteractionLaw::Unspecified) {
            return None;
        }
        let rows = self.rows(xs)?;
        rows.into_iter()
            .zip(xs)
            .map(|(row, &x)| row.checked_sub(self.value(x, x)?))
            .collect()
    }

    /// Prove the law equal to `cost` at every integer pair, and derive the
    /// sorted prefix evaluation. Rust arithmetic is outside the proof.
    pub fn lean(&self, cost: &PairCost) -> String {
        let poly = |p: &[i128], v: &str| {
            let parts: Vec<_> = p
                .iter()
                .enumerate()
                .filter(|(_, c)| **c != 0)
                .map(|(i, c)| format!("({c}){}", format!(" * {v}").repeat(i)))
                .collect();
            if parts.is_empty() {
                "0".into()
            } else {
                parts.join(" + ")
            }
        };
        let binder = |p: &[i128], v: &'static str| {
            if p.iter().skip(1).any(|c| *c != 0) {
                v
            } else {
                "_"
            }
        };
        let terms = |piece: &Piece| {
            let parts: Vec<_> = piece
                .terms
                .iter()
                .map(|(left, s)| {
                    let right = &self.statistics[*s];
                    format!(
                        "(fun {} => {}, fun {} => {})",
                        binder(left, "x"),
                        poly(left, "x"),
                        binder(right, "y"),
                        poly(right, "y")
                    )
                })
                .collect();
            format!("[{}]", parts.join(", "))
        };
        let (last, cuts) = self.pieces.split_last().unwrap();
        let pieces: Vec<_> = cuts
            .iter()
            .map(|p| {
                let (a, b) = p.cut.unwrap();
                let x = if a == 0 { "_" } else { "x" };
                format!(
                    "(fun {x} => {}, {})",
                    poly(&[b.into(), a.into()], "x"),
                    terms(p)
                )
            })
            .collect();
        let (xv, yv) = cost.uses();
        let (xb, yb) = (if xv { "x" } else { "_" }, if yv { "y" } else { "_" });
        format!(
            "{}\n{}\n{}
namespace Prefixes
def cost ({xb} {yb} : Int) : Int := {}
def pieces : List ((Int → Int) × Terms) := [{}]
def last : Terms := {}

theorem same (x y : Int) : cost x y = value pieces last x y := by
  simp [cost, value, pieces, last, terms] <;> grind

theorem rows (xs : List Int) (x : Int) :
    (xs.map (cost x)).sum = fast (sort xs) pieces last x 0 :=
  row cost pieces last same xs x

theorem inserted {{f : List Int → Int}} (h : Gaps.Stable f)
    (pair : ∀ x y, f [x,y] = cost x y) (xs : List Int) (x : Int) :
    f (x::xs) - f xs = fast (sort xs) pieces last x 0 :=
  contribution h cost pair pieces last same xs x
#print axioms rows
#print axioms inserted
end Prefixes
",
            include_str!("../../verification/Gaps.lean"),
            include_str!("../../verification/Interactions.lean"),
            include_str!("../../verification/Prefixes.lean"),
            cost.lean(),
            pieces.join(", "),
            terms(last),
        )
    }
}
