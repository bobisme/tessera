//! Sum a polynomial over all ordered pairs. The planner only knows how
//! to expand +, - and * and separate powers of independent indices.
use super::{black_box, sample};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
enum Token {
    X,
    Y,
    Add,
    Sub,
    Mul,
}
use Token::*;
const PRODUCT: &[Token] = &[X, Y, Mul];
const DISTANCE: &[Token] = &[X, Y, Sub, X, Y, Sub, Mul];
const MIXED: &[Token] = &[X, Y, Mul, X, Add, Y, X, Sub, Mul];
type Poly = BTreeMap<(usize, usize), i64>;

// The envelope bounds *all* terms before cancellation. Bound each
// intermediate expression too, even if a later multiplication by zero
// would erase it. Inputs have the producer guarantee |x| <= 128.
struct Plan {
    terms: Poly,
    degree: usize,
    limit: usize,
}

impl Plan {
    fn derive(expr: &[Token]) -> Option<Self> {
        let mut stack: Vec<(Poly, u128)> = Vec::new();
        for &op in expr {
            let mut terms = Poly::new();
            let bound = match op {
                X | Y => {
                    terms.insert(if matches!(op, X) { (1, 0) } else { (0, 1) }, 1);
                    128
                }
                _ => {
                    let (b, v) = stack.pop()?;
                    let (a, u) = stack.pop()?;
                    match op {
                        Mul => {
                            for (&(i, j), &c) in &a {
                                for (&(k, l), &d) in &b {
                                    let t = terms.entry((i + k, j + l)).or_default();
                                    *t = t.checked_add(c.checked_mul(d)?)?;
                                }
                            }
                            u * v
                        }
                        Add | Sub => {
                            terms = a;
                            for (key, c) in b {
                                let t = terms.entry(key).or_default();
                                *t = if matches!(op, Add) {
                                    t.checked_add(c)?
                                } else {
                                    t.checked_sub(c)?
                                };
                            }
                            u + v
                        }
                        _ => unreachable!(),
                    }
                }
            };
            if bound > i64::MAX as u128 {
                return None;
            }
            stack.push((terms, bound));
        }
        let (terms, bound) = stack.pop()?;
        if !stack.is_empty() {
            return None;
        }
        // Both axes traverse the same collection: S_i S_j = S_j S_i.
        let mut canonical = Poly::new();
        for ((i, j), c) in terms {
            let t = canonical.entry((i.min(j), i.max(j))).or_default();
            *t = t.checked_add(c)?;
        }
        canonical.retain(|_, c| *c != 0);
        let terms = canonical;
        let degree = terms.keys().map(|&(_, j)| j).max().unwrap_or(0);
        let limit = ((i64::MAX as u128) / bound).isqrt() as usize;
        Some(Self {
            terms,
            degree,
            limit,
        })
    }

    fn build(&self, xs: &[i8]) -> Option<Vec<i64>> {
        if xs.len() > self.limit {
            return None;
        }
        let mut sums = vec![0; self.degree + 1];
        for &x in xs {
            update(&mut sums, x, 1);
        }
        Some(sums)
    }
    fn answer(&self, s: &[i64]) -> i64 {
        self.terms.iter().map(|(&(i, j), &c)| c * s[i] * s[j]).sum()
    }
    fn run(&self, xs: &[i8]) -> Option<i64> {
        Some(self.answer(&self.build(xs)?))
    }
}

fn update(s: &mut [i64], x: i8, sign: i64) {
    s[0] += sign;
    let mut p = sign;
    for t in &mut s[1..] {
        p *= x as i64;
        *t += p;
    }
}

// Independent direct evaluation in source order, without a token
// interpreter in the inner loop of the timed reference.
fn direct(xs: &[i8], f: impl Fn(i64, i64) -> i64) -> i64 {
    let mut total = 0;
    for &x in xs {
        for &y in xs {
            total += f(x as i64, y as i64);
        }
    }
    total
}

pub fn run() {
    // Cross-check all (a op b) op (c op d) trees. No timed reference
    // depends on the optimizer, including the handling of subtraction.
    let mut trees = Vec::new();
    for a in [X, Y] {
        for b in [X, Y] {
            for op in [Add, Sub, Mul] {
                trees.push([a, b, op]);
            }
        }
    }
    let apply = |op, x: i64, y: i64| match op {
        Add => x + y,
        Sub => x - y,
        Mul => x * y,
        _ => unreachable!(),
    };
    let mut count = 0;
    for &[a, b, l] in &trees {
        for &[c, d, r] in &trees {
            for op in [Add, Sub, Mul] {
                let plan = Plan::derive(&[a, b, l, c, d, r, op]).unwrap();
                for xs in [&[][..], &[-128, 127], &[1, -3, 7, 9, 10]] {
                    assert_eq!(
                        plan.run(xs),
                        Some(direct(xs, |x, y| {
                            let get = |v| if matches!(v, X) { x } else { y };
                            apply(op, apply(l, get(a), get(b)), apply(r, get(c), get(d)))
                        }))
                    );
                }
                count += 1;
            }
        }
    }
    eprintln!("{count} generated expressions passed");
    bench("product", PRODUCT, |x, y| x * y);
    bench("distance", DISTANCE, |x, y| (x - y) * (x - y));
    bench("mixed", MIXED, |x, y| (x * y + x) * (y - x));
    let mixed = Plan::derive(MIXED).unwrap();
    assert!(mixed.run(&vec![0; mixed.limit + 1]).is_none());
    assert!(
        Plan::derive(&[
            X, X, Mul, X, Mul, X, Mul, X, Mul, X, Mul, X, Mul, X, Mul, X, Mul
        ])
        .is_none()
    );
}

fn bench(tag: &str, expr: &[Token], f: impl Fn(i64, i64) -> i64 + Copy) {
    let plan = Plan::derive(expr).unwrap();
    eprintln!("{tag}: {:?}, n <= {}", plan.terms, plan.limit);
    for n in 0..=5 {
        for mut code in 0..5usize.pow(n) {
            let xs: Vec<_> = (0..n)
                .map(|_| {
                    let x = [-128, -1, 0, 1, 127][code % 5];
                    code /= 5;
                    x
                })
                .collect();
            assert_eq!(plan.run(&xs), Some(direct(&xs, f)));
        }
    }
    for n in [16, 256, 4096] {
        let xs: Vec<_> = (0..n).map(|i| (73 * i) as i8).collect();
        assert_eq!(plan.run(&xs), Some(direct(&xs, f)));
        sample(&format!("{tag}.direct"), n, || direct(black_box(&xs), f));
        sample(&format!("{tag}.derived"), n, || {
            plan.run(black_box(&xs)).unwrap()
        });
    }
    let mut xs: Vec<_> = (0..32768).map(|i| (73 * i) as i8).collect();
    let mut state = plan.build(&xs).unwrap();
    for i in 0..128 {
        let at = i * 251;
        update(&mut state, xs[at], -1);
        xs[at] = i as i8;
        update(&mut state, xs[at], 1);
        assert_eq!(plan.answer(&state), plan.run(&xs).unwrap());
    }
    sample(&format!("{tag}.rebuild"), 1, || {
        plan.run(black_box(&xs)).unwrap()
    });
    let mut at = 0;
    sample(&format!("{tag}.edit"), 1, || {
        at = (at + 251) % xs.len();
        update(&mut state, xs[at], -1);
        xs[at] = xs[at].wrapping_add(1);
        update(&mut state, xs[at], 1);
        plan.answer(&state)
    });
    assert_eq!(plan.answer(&state), plan.run(&xs).unwrap());
    // Sliding windows are deletions and insertions in the same summary.
    let k = 128;
    let rebuild = |xs: &[i8]| {
        xs.windows(k)
            .map(|w| plan.run(w).unwrap())
            .collect::<Vec<_>>()
    };
    let rolling = |xs: &[i8]| {
        let mut s = plan.build(&xs[..k]).unwrap();
        let mut out = Vec::with_capacity(xs.len() - k + 1);
        out.push(plan.answer(&s));
        for i in k..xs.len() {
            update(&mut s, xs[i - k], -1);
            update(&mut s, xs[i], 1);
            out.push(plan.answer(&s));
        }
        out
    };
    assert_eq!(rebuild(&xs), rolling(&xs));
    sample(&format!("{tag}.windows"), xs.len() - k + 1, || {
        rebuild(black_box(&xs))
    });
    sample(&format!("{tag}.rolling"), xs.len() - k + 1, || {
        rolling(black_box(&xs))
    });
}
