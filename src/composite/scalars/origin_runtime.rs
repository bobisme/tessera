//! Runtime witnesses and stable row operations shared by the evaluator and CPU builds.
use super::runtime::{Opaque, Scalar};
use super::table_storage::{Key, Table};
#[allow(unused_imports)]
use crate::integer::prelude::*;

pub(super) fn mint(value: &Scalar) -> Scalar {
    let value = match value {
        Scalar::Dense { cells, .. } => Scalar::Seq(cells.clone().into()),
        value => value.clone(),
    };
    Scalar::Branded(Opaque::new(()), value.into())
}

fn unpack(value: &Scalar) -> (&Opaque<()>, &Scalar) {
    let Scalar::Branded(witness, payload) = value else {
        unreachable!("checked branded operand");
    };
    (witness, payload)
}

pub(super) fn payload(value: &Scalar) -> &Scalar {
    unpack(value).1
}

pub(super) fn derive(value: &Scalar, parent: &Scalar) -> Scalar {
    Scalar::Branded(unpack(parent).0.clone(), value.clone().into())
}

fn aligned<'a>(
    left: &'a Scalar,
    right: &'a Scalar,
) -> Result<(&'a [Scalar], &'a [Scalar]), &'static str> {
    let (a, left) = unpack(left);
    let (b, right) = unpack(right);
    if a != b {
        return Err("origin mismatch between runtime witnesses");
    }
    let (Scalar::Seq(left), Scalar::Seq(right)) = (left, right) else {
        unreachable!("checked aligned sequences");
    };
    if left.len() != right.len() {
        return Err("aligned sequences disagree on length");
    }
    Ok((left, right))
}

pub(super) fn select(rows: &Scalar, mask: &Scalar) -> Result<Scalar, &'static str> {
    let (rows, mask) = aligned(rows, mask)?;
    Ok(Scalar::Seq(
        rows.iter()
            .zip(mask)
            .filter(|(_, keep)| keep.boolean())
            .map(|(row, _)| row.clone())
            .collect(),
    ))
}

pub(super) fn zip(left: &Scalar, right: &Scalar) -> Result<Scalar, &'static str> {
    let (left, right) = aligned(left, right)?;
    Ok(Scalar::Seq(
        left.iter()
            .zip(right)
            .map(|(left, right)| Scalar::Tuple([left.clone(), right.clone()].into()))
            .collect(),
    ))
}

pub(super) const DENSE_INDEX_BYTES: usize = 1024 * 1024;

struct DenseIndex {
    min: i64,
    offsets: Vec<usize>,
    rows: Vec<usize>,
}

impl DenseIndex {
    fn bucket(key: &Scalar, min: i64) -> Option<usize> {
        let Scalar::Int(key) = key else {
            unreachable!("checked integer join key");
        };
        // The index has only keys of one word, so a larger one is not in it.
        let key = key.word_or_error().ok()?;
        usize::try_from(i128::from(key) - i128::from(min)).ok()
    }

    fn build(min: i64, width: usize, right: &[Scalar]) -> Option<Self> {
        let entries = (width + 1).checked_add(right.len())?;
        if entries > DENSE_INDEX_BYTES / size_of::<usize>()
            || width > right.len().saturating_mul(4).max(64)
        {
            return None;
        }
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(width + 1).ok()?;
        offsets.resize(width + 1, 0);
        let mut rows = Vec::new();
        rows.try_reserve_exact(right.len()).ok()?;
        rows.resize(right.len(), 0);
        for row in right {
            let bucket = Self::bucket(row.field(0), min)?;
            *offsets.get_mut(bucket).filter(|_| bucket < width)? += 1;
        }
        let mut end = 0;
        for count in &mut offsets {
            end += *count;
            *count = end;
        }
        // Scatter backwards from the bucket ends to keep right-row order.
        for (position, row) in right.iter().enumerate().rev() {
            let bucket = Self::bucket(row.field(0), min).expect("counted domain");
            offsets[bucket] -= 1;
            rows[offsets[bucket]] = position;
        }
        Some(Self { min, offsets, rows })
    }

    fn get(&self, key: &Scalar) -> &[usize] {
        if let Some(bucket) = Self::bucket(key, self.min)
            && bucket < self.offsets.len() - 1
        {
            &self.rows[self.offsets[bucket]..self.offsets[bucket + 1]]
        } else {
            &[]
        }
    }
}

pub(super) fn join(
    left: &Scalar,
    right: &Scalar,
    left_join: bool,
    optimize: bool,
    domain: Option<(i64, usize)>,
) -> Result<Scalar, &'static str> {
    let (Scalar::Seq(left), Scalar::Seq(right)) = (payload(left), payload(right)) else {
        unreachable!("checked join inputs");
    };
    if optimize && (left.is_empty() || (!left_join && right.is_empty())) {
        return Ok(Scalar::Seq([].into()));
    }
    let dense = domain
        .filter(|_| !right.is_empty())
        .and_then(|(min, width)| DenseIndex::build(min, width, right));
    let mut index = Table::<Vec<&Scalar>>::default();
    if dense.is_none() {
        for row in right.iter() {
            let key = Key::try_from(row.field(0)).expect("checked hashable key");
            index.get_or_insert(key, Vec::new()).push(row.field(1));
        }
    }
    let mut joined = Vec::new();
    for row in left.iter() {
        let (positions, matches) = if let Some(dense) = &dense {
            (dense.get(row.field(0)), &[][..])
        } else {
            let key = Key::try_from(row.field(0)).expect("checked hashable key");
            (
                &[][..],
                index.get(&key).map(Vec::as_slice).unwrap_or_default(),
            )
        };
        let count = positions.len() + matches.len();
        let missing = left_join && count == 0;
        joined
            .try_reserve(count + usize::from(missing))
            .map_err(|_| "cannot allocate joined rows")?;
        let tuple =
            |value| Scalar::Tuple([row.field(0).clone(), row.field(1).clone(), value].into());
        for value in matches
            .iter()
            .copied()
            .chain(positions.iter().map(|&p| right[p].field(1)))
        {
            let value = if left_join {
                Scalar::Option(Some(value.clone().into()))
            } else {
                value.clone()
            };
            joined.push(tuple(value));
        }
        if missing {
            joined.push(tuple(Scalar::Option(None)));
        }
    }
    Ok(Scalar::Seq(joined.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_requires_the_same_live_witness_even_for_equal_lengths() {
        let rows = mint(&Scalar::Seq([Scalar::int(1)].into()));
        let mask = Scalar::Seq([Scalar::Bool(true)].into());
        let foreign = mint(&mask);
        let local = derive(&mask, &rows);

        assert_eq!(
            select(&rows, &foreign).unwrap_err(),
            "origin mismatch between runtime witnesses"
        );
        assert!(select(&rows, &local).is_ok());
        assert_eq!(
            zip(&rows, &derive(&Scalar::Seq([].into()), &rows)).unwrap_err(),
            "aligned sequences disagree on length"
        );
    }

    #[test]
    fn dense_index_checks_density_and_combined_buffer_budget_before_building() {
        assert!(DenseIndex::build(0, 65, &[Scalar::Unit]).is_none());
        let too_many_rows = vec![Scalar::Unit; DENSE_INDEX_BYTES / size_of::<usize>()];
        assert!(DenseIndex::build(0, 1, &too_many_rows).is_none());
    }
}
