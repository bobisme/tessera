fn checked_sum(row: &[i64]) -> Option<i64> {
    row.iter().copied().try_fold(0i64, i64::checked_add)
}
fn rolling(x: &[i64], w: usize) -> impl Iterator<Item = i64> + '_ {
    let mut total = 0i64;
    x.windows(w).enumerate().map(move |(i, row)| {
        total = if i == 0 {
            row.iter().copied().fold(0i64, i64::wrapping_add)
        } else {
            total.wrapping_sub(x[i - 1]).wrapping_add(row[w - 1])
        };
        total
    })
}
fn rolling_map(n: usize, w: usize, at: impl Fn(usize) -> i64) -> impl Iterator<Item = i64> {
    let mut total = (0..w.min(n)).map(&at).fold(0i64, i64::wrapping_add);
    std::iter::once(total)
        .take((n >= w) as usize)
        .chain((w..n).map(move |i| {
            total = total.wrapping_sub(at(i - w)).wrapping_add(at(i));
            total
        }))
}
fn magnitude(x: &[i64]) -> u128 {
    x.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0).max(1) as u128
}
