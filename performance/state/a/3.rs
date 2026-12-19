pub fn solve(xs: &[i64], w: usize) -> Vec<i64> {
    if w == 0 || w > xs.len() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(xs.len() - w + 1);
    let (mut m1, mut m2, mut m3, mut m4) = (0, 0, 0, 0);
    let (mut m5, mut m6, mut m7, mut m8) = (0, 0, 0, 0);
    let mut update = |x: i64, y: i64| {
        let (a, b) = (x * x, y * y);
        let (c, d) = (a * x, b * y);
        let (e, f) = (a * a, b * b);
        m1 += x - y;
        m2 += a - b;
        m3 += c - d;
        m4 += e - f;
        m5 += e * x - f * y;
        m6 += c * c - d * d;
        m7 += e * c - f * d;
        m8 += e * e - f * f;
        2 * (w as i64 * m8 + m2 * m6 + 2 * (m4 * m4 - m1 * m7 - m3 * m5))
    };
    for &x in &xs[..w - 1] {
        update(x, 0);
    }
    out.push(update(xs[w - 1], 0));
    for (&x, &y) in xs[w..].iter().zip(xs) {
        out.push(update(x, y));
    }
    out
}
