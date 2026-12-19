pub fn prefix(v: &[i64], k: usize, desc: bool) -> Option<Vec<i64>> {
    if k > v.len() {
        return None;
    }
    if k == 0 {
        return Some(vec![]);
    }
    let cmp = |a: &i64, b: &i64| if desc { b.cmp(a) } else { a.cmp(b) };
    if k <= 16 && k <= v.len() / 8 {
        let mut best = Vec::with_capacity(k);
        for &x in v {
            if best.len() == k && !cmp(&x, &best[k - 1]).is_lt() {
                continue;
            }
            let i = best.partition_point(|y| cmp(y, &x).is_lt());
            if best.len() == k {
                best.pop();
            }
            best.insert(i, x);
        }
        return Some(best);
    }
    let mut work = v.to_vec();
    if k <= v.len() / 2 {
        work.select_nth_unstable_by(k - 1, cmp);
        work.truncate(k);
    }
    work.sort_unstable_by(cmp);
    work.truncate(k);
    Some(work)
}
