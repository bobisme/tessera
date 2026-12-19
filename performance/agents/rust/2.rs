pub fn solve(xs: &[i64]) -> Vec<i64> {
    let mut counts = std::collections::HashMap::with_capacity(xs.len());
    for (i, &x) in xs.iter().enumerate() {
        counts.entry(x).or_insert((0usize, i)).0 += 1;
    }

    let mut best = [(usize::MAX, usize::MAX, 0i64); 5];
    for (x, (count, first)) in counts {
        let candidate = (count, first, x);
        if candidate < best[4] {
            let mut i = 4;
            while i > 0 && candidate < best[i - 1] {
                best[i] = best[i - 1];
                i -= 1;
            }
            best[i] = candidate;
        }
    }
    best.iter().map(|&(_, _, x)| x).collect()
}
