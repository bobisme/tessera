// structured conflict at src/ratio.rs
// side epoch blob: 89da2986bf0278978dbfe2822800ae64cceae818
// side large-ints blob: 6a48afee1af2a7a62a059a0de6f6ecafd0936c87

<<<<<<< epoch (current)
//! `÷` of two whole numbers (bn-264m9). Generated CPU code has this file too;
//! `native_ssa::ratio` emits the same function.

/// Every whole number up to this size is a binary64 number.
const EXACT: u64 = 1 << 53;

/// The F64 nearest to the exact quotient, ties to even. Rounding both numbers
/// first can be wrong by more than one unit in the last place.
#[inline(always)]
pub(crate) fn quotient(n: i64, d: i64) -> f64 {
    if n.unsigned_abs().max(d.unsigned_abs()) <= EXACT {
        n as f64 / d as f64
    } else {
        rounded_once(n, d)
    }
}

#[cold]
fn rounded_once(n: i64, d: i64) -> f64 {
    if n == 0 || d == 0 {
        return n as f64 / d as f64;
    }
    // At least 64 bits of the quotient, and one more that says whether
    // anything follows them.
    let shift = 64 + n.unsigned_abs().leading_zeros();
    let (top, bottom) = (
        u128::from(n.unsigned_abs()) << shift,
        u128::from(d.unsigned_abs()),
    );
    let bits = top / bottom | u128::from(top % bottom != 0);
    let size = bits as f64 * f64::from_bits(u64::from(1023 - shift) << 52);
    if (n < 0) == (d < 0) { size } else { -size }
}
||||||| base
=======
//! `÷` of two whole numbers (bn-264m9). Generated CPU code has this file too;
//! `native_ssa::ratio` emits the same function.

/// Every whole number up to this size is a binary64 number.
const EXACT: u64 = 1 << 53;

/// The F64 nearest to the exact quotient, ties to even. Rounding both numbers
/// first can be wrong by more than one unit in the last place.
#[inline(always)]
pub(crate) fn quotient(n: i64, d: i64) -> f64 {
    if n.unsigned_abs().max(d.unsigned_abs()) <= EXACT {
        n as f64 / d as f64
    } else {
        rounded_once(n, d)
    }
}

#[cold]
fn rounded_once(n: i64, d: i64) -> f64 {
    if n == 0 || d == 0 {
        return n as f64 / d as f64;
    }
    // At least 64 bits of the quotient, and one more that says whether
    // anything follows them.
    let shift = 64 + n.unsigned_abs().leading_zeros();
    let (top, bottom) = (u128::from(n.unsigned_abs()) << shift, u128::from(d.unsigned_abs()));
    let bits = top / bottom | u128::from(top % bottom != 0);
    let size = bits as f64 * f64::from_bits(u64::from(1023 - shift) << 52);
    if (n < 0) == (d < 0) { size } else { -size }
}
>>>>>>> large-ints (workspace changes)
