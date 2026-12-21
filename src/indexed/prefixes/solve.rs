//! Exact fitting and factoring of small integer coefficient matrices.
use super::Poly;

// Solve modulo a large prime and lift to signed integers. Fractional
// solutions do not lift correctly; the check on every sample rejects them.
const P: i128 = (1 << 61) - 1;

fn inverse(a: i128) -> i128 {
    let (mut base, mut power, mut result) = (a.rem_euclid(P), P - 2, 1);
    while power > 0 {
        if power & 1 == 1 {
            result = result * base % P;
        }
        base = base * base % P;
        power >>= 1;
    }
    result
}

/// Coefficients c[i][j] of x^i y^j that reproduce every sample.
pub(super) fn fit(samples: &[(i64, i64, i128)], dx: usize, dy: usize) -> Option<Vec<Poly>> {
    let width = (dx + 1) * (dy + 1);
    // Reduced rows, each with its pivot scaled to one.
    let mut basis: Vec<(usize, Vec<i128>)> = Vec::new();
    for &(x, y, v) in samples {
        if basis.len() == width {
            break;
        }
        let mut row = Vec::with_capacity(width + 1);
        for i in 0..=dx {
            for j in 0..=dy {
                let term = i128::from(x).pow(i as u32) * i128::from(y).pow(j as u32);
                row.push(term.rem_euclid(P));
            }
        }
        row.push(v.rem_euclid(P));
        for (pivot, other) in &basis {
            let scale = row[*pivot];
            if scale != 0 {
                for (a, b) in row.iter_mut().zip(other) {
                    *a = (*a - scale * b).rem_euclid(P);
                }
            }
        }
        let Some(pivot) = row.iter().position(|c| *c != 0) else {
            continue;
        };
        if pivot == width {
            return None; // Inconsistent equation.
        }
        let scale = inverse(row[pivot]);
        row.iter_mut().for_each(|c| *c = *c * scale % P);
        for (_, other) in &mut basis {
            let scale = other[pivot];
            for (a, b) in other.iter_mut().zip(&row) {
                *a = (*a - scale * b).rem_euclid(P);
            }
        }
        basis.push((pivot, row));
    }
    // Coefficients the samples do not determine stay zero.
    let mut c = vec![vec![0; dy + 1]; dx + 1];
    for (pivot, row) in basis {
        let v = row[width];
        c[pivot / (dy + 1)][pivot % (dy + 1)] = if v > P / 2 { v - P } else { v };
    }
    samples
        .iter()
        .all(|&(x, y, v)| {
            c.iter()
                .rev()
                .try_fold(0i128, |acc, row| {
                    acc.checked_mul(x.into())?
                        .checked_add(super::eval(row, y.into())?)
                })
                .is_some_and(|got| got == v)
        })
        .then_some(c)
}

fn gcd(a: i128, b: i128) -> i128 {
    if b == 0 { a.abs() } else { gcd(b, a % b) }
}

/// Write C as U H, where H is in echelon form with primitive integer rows
/// (their common factors move to U). Its row count is the
/// rank of C, the fewest products g(x)h(y) that add up to this polynomial.
/// Returns (column of U, row of H) pairs.
pub(super) fn factor(c: Vec<Poly>) -> Option<Vec<(Poly, Poly)>> {
    let mut work = c.clone();
    let columns = c[0].len();
    let mut rank = 0;
    let mut pivots = Vec::new();
    for j in 0..columns {
        // Euclid's algorithm down the column.
        while let Some(best) = (rank..work.len())
            .filter(|&i| work[i][j] != 0)
            .min_by_key(|&i| work[i][j].unsigned_abs())
        {
            work.swap(rank, best);
            let base = work[rank].clone();
            let mut done = true;
            for row in &mut work[rank + 1..] {
                let q = row[j] / base[j];
                for (a, b) in row.iter_mut().zip(&base) {
                    *a = a.checked_sub(q.checked_mul(*b)?)?;
                }
                done &= row[j] == 0;
            }
            if done {
                if base[j] < 0 {
                    work[rank].iter_mut().for_each(|a| *a = -*a);
                }
                // A canonical form lets pieces share equal statistics.
                let base = work[rank].clone();
                for row in &mut work[..rank] {
                    let q = row[j].div_euclid(base[j]);
                    for (a, b) in row.iter_mut().zip(&base) {
                        *a = a.checked_sub(q.checked_mul(*b)?)?;
                    }
                }
                pivots.push(j);
                rank += 1;
                break;
            }
        }
        if rank == work.len() {
            break;
        }
    }
    work.truncate(rank);
    let mut left = vec![vec![0; c.len()]; rank];
    for (i, mut row) in c.into_iter().enumerate() {
        for (r, &j) in pivots.iter().enumerate() {
            let q = row[j] / work[r][j];
            for (a, b) in row.iter_mut().zip(&work[r]) {
                *a = a.checked_sub(q.checked_mul(*b)?)?;
            }
            left[r][i] = q;
        }
        debug_assert!(row.iter().all(|a| *a == 0));
    }
    for (g, h) in left.iter_mut().zip(&mut work) {
        let content = h.iter().fold(0, |a, b| gcd(a, *b));
        h.iter_mut().for_each(|b| *b /= content);
        for a in g {
            *a = a.checked_mul(content)?;
        }
    }
    Some(left.into_iter().zip(work).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factors_reproduce_the_matrix_with_its_rank() {
        for (c, rank) in [
            (vec![vec![0, -1], vec![1, 0]], 2),
            (vec![vec![-2, 1], vec![-2, 1]], 1),
            (vec![vec![0, 0, 1], vec![0, -2, 0], vec![1, 0, 0]], 3),
            (vec![vec![4, 6], vec![6, 9]], 1),
            (vec![vec![2, 3], vec![4, 5], vec![6, 8]], 2),
            (vec![vec![0, 0]], 0),
        ] {
            let parts = factor(c.clone()).unwrap();
            assert_eq!(parts.len(), rank, "{c:?}");
            for (i, row) in c.iter().enumerate() {
                for (j, v) in row.iter().enumerate() {
                    assert_eq!(parts.iter().map(|(g, h)| g[i] * h[j]).sum::<i128>(), *v);
                }
            }
        }
    }

    #[test]
    fn fractional_coefficients_are_refused() {
        let half: Vec<_> = (0..9)
            .map(|x| (x, 0, i128::from(x * (x - 1) / 2)))
            .collect();
        assert!(fit(&half, 4, 0).is_none());
    }
}
