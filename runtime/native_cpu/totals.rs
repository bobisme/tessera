// The exact `sum` and `product` of whole numbers: None only if the result
// itself does not fit in 64 bits. Loops add and multiply words with a check and
// come here for the few inputs where a step does not fit, with all items again.
// Also compiled into the compiler and into programs that `tessera build` makes
// with Rust.

/// A sum of fewer than 2^64 words fits in 128 bits.
pub(crate) fn sum(items: impl Iterator<Item = i64>) -> Option<i64> {
    i64::try_from(items.map(i128::from).sum::<i128>()).ok()
}

/// The size of a product never shrinks, except to 0. So a product of more than
/// 2^63 can only become 0. One of exactly 2^63 can also become -2^63, which fits.
/// Up to that size, a product with another word fits in 128 bits.
pub(crate) fn product(mut items: impl Iterator<Item = i64>) -> Option<i64> {
    let mut product = 1_i128;
    while let Some(item) = items.next() {
        product *= i128::from(item);
        if product.unsigned_abs() > 1 << 63 {
            return items.any(|item| item == 0).then_some(0);
        }
    }
    i64::try_from(product).ok()
}

/// `sum` with the usual loop first.
pub(crate) fn sum_of(items: &[i64]) -> Option<i64> {
    let quick = items.iter().copied().try_fold(0, i64::checked_add);
    quick.or_else(|| sum(items.iter().copied()))
}

/// `product` with the usual loop first.
pub(crate) fn product_of(items: &[i64]) -> Option<i64> {
    let quick = items.iter().copied().try_fold(1, i64::checked_mul);
    quick.or_else(|| product(items.iter().copied()))
}

/// The sum of `count` numbers that count up from `start`. Each step fits if the
/// result does, as no step is larger.
pub(crate) fn range_sum(start: i64, count: u64) -> Option<i64> {
    let Some(rest) = count.checked_sub(1) else {
        return Some(0);
    };
    let half = i64::try_from(count / 2).ok()?;
    if count % 2 == 1 {
        let middle = start.checked_add(half)?;
        return i64::try_from(count).ok()?.checked_mul(middle);
    }
    let last = start.checked_add_unsigned(rest)?;
    start.checked_add(last)?.checked_mul(half)
}

/// The product of the same numbers. Without 0 it has at least the size of
/// `count` factorial, and 21 factorial does not fit.
pub(crate) fn range_product(start: i64, count: u64) -> Option<i64> {
    if start <= 0 && start.unsigned_abs() < count {
        return Some(0);
    }
    let end = (count <= 20).then_some(count as i64)?;
    product((0..end).map(|at| start + at))
}
