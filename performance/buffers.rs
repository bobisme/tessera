use super::*;
pub struct Widened(Vec<i64>);
impl Widened {
    pub fn values(&self) -> &[i64] {
        &self.0
    }
    fn from_small(xs: &[i16]) -> Self {
        Self(xs.iter().copied().map(i64::from).collect())
    }
}
const BRANCH: &str = "f(xs) ←\n  y ← xs + xs\n  z ← y - xs\n  ⟨a: z + y ∥ b: y - z⟩";

// Integer vector maps. Track references by graph edge, including outputs.
// A destination can alias either input only on its last use.
struct Step {
    op: Binary,
    left: usize,
    right: usize,
    dest: usize,
}
struct Schedule {
    steps: Vec<Step>,
    outputs: Vec<usize>,
    slots: usize,
}

impl Schedule {
    fn new(g: &Graph, reuse: bool) -> Self {
        let mut uses = g.use_counts();
        let mut ids = vec![0];
        let mut steps = vec![];
        let mut slots = 1;
        let mut free = vec![];
        for node in &g.nodes {
            let Op::Binary(op, b) = node.op else {
                panic!("maps only")
            };
            assert_eq!(node.ty, Ty::Vector);
            let a = node.source;
            for id in [a, b] {
                uses[id] -= 1;
                if reuse && uses[id] == 0 {
                    free.push(ids[id]);
                }
            }
            let dest = free.pop().unwrap_or_else(|| {
                slots += 1;
                slots - 1
            });
            steps.push(Step {
                op,
                left: ids[a],
                right: ids[b],
                dest,
            });
            ids.push(dest);
        }
        let outputs = g.outputs.iter().map(|(_, id)| ids[*id]).collect();
        Self {
            steps,
            outputs,
            slots,
        }
    }

    fn execute(&self, input: Vec<i64>) -> Option<Vec<Vec<i64>>> {
        let n = input.len();
        let mut pool = vec![input];
        for _ in 1..self.slots {
            pool.push(vec![0; n]);
        }
        for s in &self.steps {
            let [a, b, d] = [s.left, s.right, s.dest];
            for i in 0..n {
                let (x, y) = (pool[a][i], pool[b][i]);
                pool[d][i] = match s.op {
                    Binary::Add => x.checked_add(y)?,
                    Binary::Sub => x.checked_sub(y)?,
                    Binary::Mul => x.checked_mul(y)?,
                    _ => unreachable!(),
                };
            }
        }
        Some(pool)
    }
}

pub fn run() {
    let pair = parse(PAIR).unwrap();
    for n in 0..128 {
        let small: Vec<_> = (0..n).map(|x| (x * 17891) as i16).collect();
        let xs: Vec<_> = small.iter().copied().map(i64::from).collect();
        let v = pair.execute(xs.clone(), false).unwrap();
        let (Value::Int(a), Value::Int(b)) = (&v[pair.outputs[0].1], &v[pair.outputs[1].1]) else {
            unreachable!()
        };
        let expected = Some((*a, *b));
        assert_eq!(pair_checked(&xs), expected);
        assert_eq!(pair_split(&small), expected);
        assert_eq!(pair_fused(&small), expected);
        assert_eq!(pair_scan(&xs), expected);
        assert_eq!(pair_known(&Widened::from_small(&small)), expected);
    }
    assert_eq!(pair_scan(&[i64::MAX]), None);
    assert_eq!(
        pair_fused(&[i16::MIN, i16::MAX]),
        pair_checked(&[-32768, 32767])
    );
    for source in [BRANCH, "f(xs) ← ⟨orig: xs ∥ sq: xs²⟩", "f(xs) ← (xs + xs)²"] {
        let g = parse(source).unwrap();
        for reuse in [false, true] {
            let p = Schedule::new(&g, reuse);
            for xs in [vec![], vec![-3, 0, 7], vec![i64::MIN], vec![i64::MAX]] {
                let actual = p.execute(xs.clone()).map(|pool| {
                    p.outputs
                        .iter()
                        .map(|&i| pool[i].clone())
                        .collect::<Vec<_>>()
                });
                let expected = g.execute(xs, false).ok().map(|v| {
                    g.outputs
                        .iter()
                        .map(|(_, id)| {
                            let Value::Vector(out) = &v[*id] else {
                                unreachable!()
                            };
                            out.clone()
                        })
                        .collect::<Vec<_>>()
                });
                assert_eq!(actual, expected);
            }
        }
    }
    for n in [1 << 14, 1 << 20, 1 << 23] {
        let small: Vec<_> = (0..n).map(|i| i as i16).collect();
        let producer = Widened::from_small(&small);
        let xs = &producer.0;
        assert_eq!(pair_fused(&small), pair_checked(xs));
        sample("pair.checked", n, || pair_checked(black_box(&xs)));
        sample("pair.scan", n, || pair_scan(black_box(&xs)));
        sample("pair.known.i64", n, || pair_known(black_box(&producer)));
        sample("pair.split.i16", n, || pair_split(black_box(&small)));
        sample("pair.fused.i16", n, || pair_fused(black_box(&small)));
        for reuse in [false, true] {
            let p = Schedule::new(&parse(BRANCH).unwrap(), reuse);
            sample(&format!("branch.{}slots", p.slots), n, || {
                p.execute(black_box(xs).clone()).unwrap()
            });
        }
    }
}
