// Center on the first element. The running sum of squares is a prefix
// of a single row, so overflow there implies failure of the full sum.
pub(crate) fn distance(xs: &[i64]) -> Result<i64, String> {
    let Some(&origin) = xs.first() else {
        return Ok(0);
    };
    let mut sum = 0i128;
    let mut energy = 0i64;
    for &x in xs {
        let d = x
            .checked_sub(origin)
            .ok_or("distance difference overflow")?;
        energy = d
            .checked_mul(d)
            .and_then(|q| energy.checked_add(q))
            .ok_or("distance energy overflow")?;
        sum += i128::from(d);
    }
    // sum² ≤ n * energy by Cauchy-Schwarz. Both fit i128 for any
    // addressable i64 slice, including the final factor of two.
    let result = 2 * (xs.len() as i128 * i128::from(energy) - sum * sum);
    i64::try_from(result).map_err(|_| "distance overflow (i64)".into())
}
