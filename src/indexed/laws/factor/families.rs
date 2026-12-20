//! Mine overlapping groups without assuming one divisor for a whole book.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug, PartialEq, Eq)]
pub struct FactorFamily {
    pub factor: Factor,
    /// Zero-based book entries. Proportional duplicates count only once.
    pub members: Vec<usize>,
}

// Any homogeneous divisor must divide every homogeneous component.
// Strip powers of xy separately: a zero constant term in H(1,t)
// represents a monomial weight, not a new interaction.
fn divisor(shape: &Shape) -> Option<Vec<i128>> {
    let mut slices = BTreeMap::new();
    for &(i, j, c) in shape {
        let row = slices
            .entry(i + j)
            .or_insert_with(|| vec![0i128; i + j + 1]);
        row[i] += i128::from(c);
        row[j] += i128::from(c);
    }
    let mut common = vec![];
    for mut row in slices.into_values() {
        let offset = row.iter().position(|&x| x != 0)?;
        let end = row.len() - offset;
        let slice = &mut row[offset..end];
        primitive(slice)?;
        common = gcd(common, slice.to_vec())?;
        if common.len() == 1 {
            break;
        }
    }
    Some(common)
}

fn canonical(mut row: Vec<i128>) -> Option<Vec<i128>> {
    if row[0] < 0 {
        for v in &mut row {
            *v = v.checked_neg()?;
        }
    }
    Some(row)
}

impl LawBook {
    /// Infer pairwise GCDs, then count distinct laws divisible by each.
    /// The ranking estimates homogeneous coefficients saved by reuse.
    /// Failed bounded arithmetic omits a suggestion, never a proof check.
    pub fn factor_families(&self) -> Vec<FactorFamily> {
        let mut seen = BTreeSet::new();
        let mut rows = Vec::new();
        for (id, shape) in self.0.iter().enumerate() {
            let mut coefficients = shape.iter().map(|t| i128::from(t.2)).collect::<Vec<_>>();
            primitive(&mut coefficients).expect("i64 coefficients");
            let sign = coefficients[0].signum();
            let key = shape
                .iter()
                .zip(coefficients)
                .map(|(&(i, j, _), v)| (i, j, v * sign))
                .collect::<Vec<_>>();
            if seen.insert(key)
                && let Some(row) = divisor(shape)
                && row.len() > 1
            {
                rows.push((id, row));
            }
        }
        let mut candidates = BTreeSet::new();
        for (j, (_, b)) in rows.iter().enumerate() {
            for (_, a) in &rows[..j] {
                if let Some(f) = gcd(a.clone(), b.clone()).and_then(canonical)
                    && f.len() > 1
                    && f.iter().eq(f.iter().rev())
                {
                    candidates.insert(f);
                }
            }
        }
        let mut groups = vec![];
        for f in candidates {
            let members = rows
                .iter()
                .filter_map(|(id, row)| {
                    (gcd(row.clone(), f.clone()).and_then(canonical).as_ref() == Some(&f))
                        .then_some(*id)
                })
                .collect::<Vec<_>>();
            if members.len() >= 2
                && let Ok(c) = f
                    .into_iter()
                    .map(i64::try_from)
                    .collect::<Result<Vec<_>, _>>()
            {
                groups.push(FactorFamily {
                    factor: Factor(c),
                    members,
                });
            }
        }
        // Stable ties retain lexicographic coefficient order, independent
        // of insertion order. Linear factors save no slots at even degrees.
        groups.sort_by_key(|g| {
            std::cmp::Reverse((
                (g.members.len() - 1) * ((g.factor.0.len() - 1) / 2),
                g.members.len(),
            ))
        });
        groups
    }
}
