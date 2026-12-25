//! Which Ints convert to F64 without rounding, whatever the input is.
//!
//! This needs only typed steps, so the type check can use it too: there, an
//! Int that is not provably exact will need a conversion (bn-264m9).
use super::{Binary, Kind, Scalar, ScalarOp, Step, text::TextOp};

type Range = (i64, i64);

/// Every whole number up to this size is a binary64 number.
const EXACT: i64 = 1 << 53;

/// Items are in memory, and a process has 2^47 bytes of it.
pub(super) const LENGTH: Range = (0, 1 << 47);

/// How many steps back to look. `x + x` reads each of its steps twice.
const DEPTH: usize = 8;

pub(super) fn converts_exactly(slot: usize, steps: &[Step], slots: &[Kind]) -> bool {
    range(slot, steps, slots, DEPTH).is_some_and(|(low, high)| low >= -EXACT && high <= EXACT)
}

/// Bounds of an Int, or of every item of a collection, that hold in every run,
/// if the type or the step gives any.
fn range(slot: usize, steps: &[Step], slots: &[Kind], depth: usize) -> Option<Range> {
    let kind = slots[slot].cell();
    let declared = match *kind {
        Kind::Int(declared) => declared,
        Kind::I64 => None,
        Kind::U8 => kind.interval(),
        _ => return None,
    };
    declared.or_else(|| {
        let depth = depth.checked_sub(1)?;
        let step = steps.get(slot.checked_sub(1)?)?;
        let of = |slot| range(slot, steps, slots, depth);
        match step.op {
            ScalarOp::Constant(Scalar::Int(ref value), _) => {
                value.word_or_error().ok().map(|value| (value, value))
            }
            ScalarOp::Text(TextOp::Length, _) => Some(LENGTH),
            ScalarOp::Ascribe(..) => of(step.src),
            ScalarOp::Binary(op, rhs) => arithmetic(op, of(step.src)?, of(rhs)?),
            _ => None,
        }
    })
}

pub(super) fn arithmetic(op: Binary, (a, b): Range, (c, d): Range) -> Option<Range> {
    Some(match op {
        Binary::Add => (a.checked_add(c)?, b.checked_add(d)?),
        Binary::Sub => (a.checked_sub(d)?, b.checked_sub(c)?),
        Binary::Mul => {
            let corners = [(a, c), (a, d), (b, c), (b, d)].map(|(x, y)| x.checked_mul(y));
            let [w, x, y, z] = corners;
            let corners = [w?, x?, y?, z?];
            (*corners.iter().min()?, *corners.iter().max()?)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every result of two numbers in the ranges is in the range of the result.
    #[test]
    fn arithmetic_holds_for_every_number_in_the_ranges() {
        let ranges = || (-4..=4).flat_map(|low| (low..=4).map(move |high| (low, high)));
        for (left, right) in ranges().flat_map(|left| ranges().map(move |right| (left, right))) {
            let results = |op: fn(i64, i64) -> i64| {
                let all: Vec<_> = (left.0..=left.1)
                    .flat_map(|a| (right.0..=right.1).map(move |b| op(a, b)))
                    .collect();
                (*all.iter().min().unwrap(), *all.iter().max().unwrap())
            };
            let exact = |op| arithmetic(op, left, right).unwrap();
            assert_eq!(exact(Binary::Add), results(|a, b| a + b));
            assert_eq!(exact(Binary::Sub), results(|a, b| a - b));
            assert_eq!(exact(Binary::Mul), results(|a, b| a * b));
        }
        for op in [Binary::Add, Binary::Mul] {
            assert_eq!(arithmetic(op, (0, i64::MAX), (0, 2)), None);
        }
        assert_eq!(arithmetic(Binary::Sub, (i64::MIN, 0), (0, 1)), None);
    }
}
