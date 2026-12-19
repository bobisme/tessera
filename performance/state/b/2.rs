pub fn solve(xs: &[i64], w: usize) -> Vec<i64> {
    if w == 0 || w > xs.len() {
        return Vec::new();
    }
    let (mut a, mut b, mut c) = (0, 0, 0);
    for &x in &xs[..w] {
        let y = x * x;
        a += x;
        b += x * y;
        c += x * y * y;
    }
    let mut out = Vec::with_capacity(xs.len() - w + 1);
    out.push(2 * (a * c - b * b));
    for (&x, &y) in xs.iter().zip(&xs[w..]) {
        let xx = x * x;
        let yy = y * y;
        a += y - x;
        b += y * yy - x * xx;
        c += y * yy * yy - x * xx * xx;
        out.push(2 * (a * c - b * b));
    }
    out
}
