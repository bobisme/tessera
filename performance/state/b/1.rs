pub fn solve(xs: &[i64], w: usize) -> Vec<i64> {
    if w == 0 || w > xs.len() {
        return Vec::new();
    }
    let n = w as i64;
    let mut sums = [0i64; 6];
    let powers = |x: i64| {
        let y = x * x;
        let z = y * x;
        [x, y, z, y * y, y * z, z * z]
    };
    for &x in &xs[..w] {
        for (s, p) in sums.iter_mut().zip(powers(x)) {
            *s += p;
        }
    }
    let score = |[a, b, c, d, e, f]: [i64; 6]| 2 * (n * f - 2 * a * e - b * d + 2 * c * c);
    let mut out = Vec::with_capacity(xs.len() - w + 1);
    out.push(score(sums));
    for (&old, &new) in xs.iter().zip(&xs[w..]) {
        let lo = powers(old);
        let hi = powers(new);
        for k in 0..6 {
            sums[k] += hi[k] - lo[k];
        }
        out.push(score(sums));
    }
    out
}
