pub fn solve(xs: &[i64], w: usize) -> Vec<i64> {
    if w == 0 || w > xs.len() {
        return Vec::new();
    }
    // On this alphabet, the contribution of each possible gap is fixed.
    let weights = [0i64, 1, 256, 6561, 65536, 390625, 1679616];
    let mut counts = [0i64; 7];
    let bin = |x: i64| (x + 3) as usize;
    let potential = |i: usize, counts: &[i64; 7]| {
        let mut sum = 0;
        for j in 0..7 {
            sum += counts[j] * weights[i.abs_diff(j)];
        }
        sum
    };
    let mut pairs = 0;
    for &x in &xs[..w] {
        let i = bin(x);
        pairs += potential(i, &counts);
        counts[i] += 1;
    }
    let mut out = Vec::with_capacity(xs.len() - w + 1);
    out.push(2 * pairs);
    for (&x, &y) in xs.iter().zip(&xs[w..]) {
        let i = bin(x);
        let j = bin(y);
        if i != j {
            counts[i] -= 1;
            pairs += potential(j, &counts) - potential(i, &counts);
            counts[j] += 1;
        }
        out.push(2 * pairs);
    }
    out
}
