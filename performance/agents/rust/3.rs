pub fn solve(xs: &[i64]) -> Vec<i64> {
    let mut best = [i64::MIN; 7];
    for &x in xs {
        if x > best[0] {
            let mut i = 0;
            while i < 6 && best[i + 1] < x {
                best[i] = best[i + 1];
                i += 1;
            }
            best[i] = x;
        }
    }
    best.to_vec()
}
