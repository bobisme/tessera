//! A sum over all pairs, one row at a time.
//!
//! The terms of one first index add up to a polynomial of its value, with
//! coefficients from the sums of powers of all values. So a whole row takes one
//! step. Only a row in which a partial sum may leave 64 bits is added term by
//! term, which finds the first failure of the reference loops.
use super::plan::{Field, magnitude};
use super::{Program, Reduction};

impl Program {
    /// The same values or failure as `reference`, without going over all pairs
    /// where that is possible.
    pub(super) fn by_rows(&self, xs: &[i64]) -> Result<Vec<i64>, String> {
        let plan = self.plan();
        let mut values = Vec::with_capacity(self.fields.len());
        for (at, (name, reduction)) in self.fields.iter().enumerate() {
            let rows = plan
                .as_ref()
                .and_then(|plan| reduction.by_rows(&plan.fields[at], xs));
            let value = rows.unwrap_or_else(|| reduction.direct(xs));
            values.push(value.map_err(|error| format!("{name}: {error}"))?);
        }
        Ok(values)
    }
}

/// A polynomial at `x`, from the coefficient of power 0.
fn at(coefficients: &[i128], x: i128) -> Option<i128> {
    coefficients
        .iter()
        .rev()
        .try_fold(0i128, |sum, &c| sum.checked_mul(x)?.checked_add(c))
}

impl Reduction {
    /// `None` if an operation of a term may overflow, or a number here does.
    fn by_rows(&self, field: &Field, xs: &[i64]) -> Option<Result<i64, String>> {
        if self.axes.len() != 2 {
            return None;
        }
        let (lo, hi) = (*xs.iter().min()?, *xs.iter().max()?);
        let (least, most) = self.interval(lo, hi)?;
        let n = xs.len() as i128;

        // The sums of each power, and the least and greatest partial sums.
        let terms = &field.pointwise;
        let powers = terms.keys().map(|&(_, j)| j).max().unwrap_or(0);
        let largest = i128::try_from(magnitude(xs)).ok()?;
        largest.checked_pow(powers as u32)?.checked_mul(n)?;
        let mut sums = vec![[0i128; 3]; powers + 1];
        for &x in xs {
            let mut power = 1;
            for [sum, low, high] in &mut sums {
                *sum += power;
                *low = (*low).min(*sum);
                *high = (*high).max(*sum);
                power = power.saturating_mul(x.into());
            }
        }
        let degree = terms.keys().map(|&(i, _)| i).max().unwrap_or(0);
        let mut exact = vec![0i128; degree + 1];
        let mut columns = vec![vec![0i128; degree + 1]; powers + 1];
        for (&(i, j), &c) in terms {
            let c = i128::from(c);
            exact[i] = exact[i].checked_add(c.checked_mul(sums[j][0])?)?;
            columns[j][i] = c;
        }

        let fits = |sum: i128| i64::try_from(sum).is_ok();
        let mut slots = vec![0; self.nodes.len()];
        let mut sum = 0i64;
        for (i, &x) in xs.iter().enumerate() {
            let before = i128::from(sum);
            let after = before.checked_add(at(&exact, x.into())?)?;
            // Partial sums of terms with one sign lie between the two.
            let safe = if least >= 0 || most <= 0 {
                fits(after)
            } else {
                // Those of others are partial sums of powers, each times what
                // `x` makes of that power.
                let (mut low, mut high) = (0i128, 0i128);
                for (column, &[_, least, most]) in columns.iter().zip(&sums) {
                    let factor = at(column, x.into())?;
                    let ends = [factor.checked_mul(least)?, factor.checked_mul(most)?];
                    low = low.checked_add(ends[0].min(ends[1]))?;
                    high = high.checked_add(ends[0].max(ends[1]))?;
                }
                let low = low.max(i128::from(least.min(0)).checked_mul(n)?);
                let high = high.min(i128::from(most.max(0)).checked_mul(n)?);
                fits(before + low) && fits(before + high)
            };
            sum = if safe {
                after as i64
            } else {
                match self.row(xs, i, sum, &mut slots) {
                    Ok(sum) => sum,
                    failure => return Some(failure),
                }
            };
        }
        Some(Ok(sum))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODIES: &[&str] = &[
        "(x[i] - x[j])²",
        "x[i] - x[j]",
        "x[i] × x[j]",
        "x[i] × x[i] × x[j]",
        "(x[i] - x[j]) × (x[i] + x[j])",
        "x[i] - x[i] × x[j]",
        "(x[j] - x[i]) × (x[i] - x[j])",
        "(x[i] - x[j])² × (x[i] - x[j])",
        "x[i] - x[i] + x[j]",
    ];

    #[test]
    fn rows_match_the_loops_at_the_limits() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for body in BODIES {
            let program = Program::parse(&format!("f(x) ← ∑i,j ({body})")).unwrap();
            // Succeeding and failing sums, and those that rows decide.
            let (mut seen, mut decided) = ([0; 2], 0);
            for _ in 0..4000 {
                let bits = 1 + next() % 63;
                let offset = if next() % 2 == 0 {
                    0
                } else {
                    next() as i64 >> (next() % 64)
                };
                let x: Vec<i64> = (0..next() % 9)
                    .map(|_| match next() % 24 {
                        0 => 0,
                        1 => i64::MIN,
                        2 => i64::MAX,
                        _ => offset.wrapping_add(next() as i64 >> bits),
                    })
                    .collect();
                let expected = program.reference(&x);
                seen[usize::from(expected.is_err())] += 1;
                let plan = program.plan().unwrap();
                if let Some(rows) = program.fields[0].1.by_rows(&plan.fields[0], &x) {
                    decided += 1;
                    let rows = rows.map(|value| vec![value]);
                    let expected = expected.clone();
                    let expected = expected.map_err(|e| e.split_once(": ").unwrap().1.to_owned());
                    assert_eq!(rows, expected, "{body}: {x:?}");
                }
                assert_eq!(program.by_rows(&x), expected, "{body}: {x:?}");
                assert_eq!(program.run(&x), expected, "{body}: {x:?}");
            }
            assert!(seen.iter().all(|&count| count > 200), "{body}: {seen:?}");
            assert!(decided > 500, "{body}: {decided}");
        }
        // The sum of the second row fits, but not its second partial sum.
        let program = Program::parse("f(x) ← ∑i,j (x[i] × x[j])").unwrap();
        let returns = [2_323_790_007, 1_161_895_003, -1_161_895_003];
        let expected = program.reference(&returns);
        assert!(expected.as_ref().unwrap_err().ends_with("(i=1, j=1)"));
        assert_eq!(program.by_rows(&returns), expected);
    }

    /// Counts the rows that are added pair by pair (bn-153pf).
    #[test]
    fn a_failing_sum_goes_over_the_pairs_of_one_row() {
        // The sum is about n² × 40,000² / 6, a little more than 64 bits hold.
        let n = 200_000i64;
        let late: Vec<i64> = (0..n).map(|i| i * 7919 % n / 5).collect();
        let program = Program::parse("f(x) ← ∑i,j (x[i] - x[j])²").unwrap();
        super::super::PAIR_ROWS.set(0);
        let small = program.run(&late[..1000]);
        assert!(small.is_ok() && super::super::PAIR_ROWS.get() == 0);
        let error = program.run(&late).unwrap_err();
        let row = error.split_once("(i=").unwrap().1.split(',').next();
        let row: i64 = row.unwrap().parse().unwrap();
        assert!(row > n / 2, "{error}");
        assert_eq!(super::super::PAIR_ROWS.get(), 1);

        // Large terms that cancel each other in all rows but the last three.
        let burst: Vec<i64> = (0..2003)
            .map(|i| match i {
                2000.. => 3_000_000_000,
                _ => 1_000_000_000 * (1 - 2 * (i % 2)),
            })
            .collect();
        let program = Program::parse("f(x) ← ∑i,j (x[i] × x[j])").unwrap();
        super::super::PAIR_ROWS.set(0);
        let error = program.run(&burst).unwrap_err();
        assert!(error.contains("(i=2000, "), "{error}");
        assert_eq!(super::super::PAIR_ROWS.get(), 1);
    }
}
