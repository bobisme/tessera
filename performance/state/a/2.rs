pub fn solve(xs: &[i64], w: usize) -> Vec<i64> {
    if w == 0 || w > xs.len() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(xs.len() - w + 1);
    let (mut m2, mut m3, mut m4) = (0, 0, 0);
    let mut update = |x: i64, y: i64| {
        let (a, b) = (x * x, y * y);
        m2 += a - b;
        m3 += a * x - b * y;
        m4 += a * a - b * b;
        2 * (m2 * m4 - m3 * m3)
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
