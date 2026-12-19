use super::stages::Stage;

// A finite equivalence class. Sliding difference commutes with box sums:
// D_d W_w = W_w D_d = W_d D_w. Prefer fewer operations and shorter windows.
pub(super) fn extract(chain: &[Stage]) -> Vec<Stage> {
    use Stage::*;
    if chain.len() > 64 {
        return chain.to_vec();
    }
    let mut choices = vec![chain.to_vec()];
    let mut cursor = 0;
    while cursor < choices.len() && choices.len() < 128 {
        let path = choices[cursor].clone();
        cursor += 1;
        for i in 0..path.len() {
            let mut next = path.clone();
            match path[i..] {
                [Window(1), ..] => {
                    next.remove(i);
                }
                [Window(w), Lag(d), ..] => next[i..i + 2].copy_from_slice(&[Lag(d), Window(w)]),
                [Lag(d), Window(w), ..] => next[i..i + 2].copy_from_slice(&[Window(d), Lag(w)]),
                _ => continue,
            }
            if !choices.contains(&next) {
                choices.push(next);
            }
        }
    }
    choices
        .into_iter()
        .min_by_key(|v| {
            let materializations = v
                .windows(2)
                .filter(|p| matches!(p, [Window(_), Lag(_)]))
                .count();
            (
                materializations,
                v.iter().map(|s| s.law().cost).sum::<u128>(),
            )
        })
        .unwrap()
}
