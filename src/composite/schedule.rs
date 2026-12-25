use super::*;
#[derive(Clone, Copy, Debug)]
pub(super) enum Route {
    Plain,
    Summary,
    Skip,
    Rank { input: usize, k: usize, desc: bool },
}
#[derive(Default)]
pub(super) struct Group {
    pub reductions: usize,
    pub power: usize,
    pub linear: usize,
    pub quadratic: usize,
    pub terms: usize,
}
impl Group {
    pub fn worthwhile(&self, n: usize) -> bool {
        let n = n as u128;
        let direct = (n * self.linear as u128)
            .saturating_add((n * n).saturating_mul(self.quadratic as u128));
        let shared = 12 + n * (2 * self.power + 2) as u128 + self.terms as u128 * 3;
        direct > shared
    }
}
pub(super) struct Schedule {
    pub routes: Vec<Route>,
    pub groups: std::collections::BTreeMap<usize, Group>,
}
impl Schedule {
    pub(super) fn cardinalities(&self, g: &Graph) -> Vec<(usize, usize, usize, usize)> {
        let uses = g.use_counts();
        let mut out = vec![];
        for (i, node) in g.nodes.iter().enumerate() {
            let keys = node.source;
            if node.op != Op::Length
                || keys == 0
                || uses[keys] != 1
                || !matches!(g.nodes[keys - 1].op, Op::KeysByCount { .. })
            {
                continue;
            }
            let counts = g.nodes[keys - 1].source;
            if counts > 0 && uses[counts] == 1 && g.nodes[counts - 1].op == Op::Frequencies {
                out.push((i + 1, keys, counts, g.nodes[counts - 1].source));
            }
        }
        out
    }
    pub fn new(g: &Graph) -> Self {
        let uses = g.use_counts();
        let mut plan = Self {
            routes: vec![Route::Plain; g.nodes.len()],
            groups: Default::default(),
        };
        for (i, node) in g.nodes.iter().enumerate() {
            let src = node.source;
            if let Op::Indexed(p) = &node.op
                && let Some(reduction) = p.plan()
            {
                let group = plan.groups.entry(src).or_default();
                group.reductions += 1;
                group.power = group.power.max(reduction.max_power);
                let (axes, work) = p.work();
                if axes == 2 {
                    group.quadratic += work;
                } else {
                    group.linear += work;
                }
                group.terms += reduction.fields[0].terms.len();
                plan.routes[i] = Route::Summary;
            }
            if let Op::Take(k) = node.op
                && src != 0
                && uses[src] == 1
            {
                let desc = g.nodes[src - 1].op == Op::Reverse;
                let sort = if desc { g.nodes[src - 1].source } else { src };
                if sort > 0 && uses[sort] == 1 && g.nodes[sort - 1].op == Op::Sort {
                    plan.routes[sort - 1] = Route::Skip;
                    if desc {
                        plan.routes[src - 1] = Route::Skip;
                    }
                    plan.routes[i] = Route::Rank {
                        input: g.nodes[sort - 1].source,
                        k,
                        desc,
                    };
                }
            }
        }
        for (i, node) in g.nodes.iter().enumerate() {
            if matches!(node.op, Op::Sum | Op::Length) && g.ty(node.source) == Ty::Vector {
                let group = plan.groups.entry(node.source).or_default();
                group.reductions += 1;
                if node.op == Op::Sum {
                    group.power = group.power.max(1);
                    group.linear += 1;
                }
                plan.routes[i] = Route::Summary;
            }
        }
        plan
    }
    pub fn explain(&self, g: &Graph) -> String {
        let mut out =
            String::from("Composite graph: checked reference fallback; ordered F64 reductions\n");
        for (id, _, _, src) in self.cardinalities(g) {
            writeln!(
                out,
                "  native %{id}: distinct keys of %{src}; bitset or histogram"
            )
            .unwrap();
        }
        for (&id, group) in &self.groups {
            if group.quadratic == 0 && group.linear <= 1 && group.terms == 0 {
                writeln!(
                    out,
                    "  %{id}: S0..S{} available for repeated queries",
                    group.power
                )
                .unwrap();
                continue;
            }
            writeln!(
                out,
                "  %{id}: share S0..S{} when {}n² + {}n > {}n + {} (estimated work)",
                group.power,
                group.quadratic,
                group.linear,
                2 * group.power + 2,
                12 + 3 * group.terms
            )
            .unwrap();
        }
        for (i, node) in g.nodes.iter().enumerate() {
            let ty = match node.ty {
                Ty::Int if g.is_i64(i + 1) => "I64".into(),
                ty => format!("{ty:?}"),
            };
            writeln!(
                out,
                "%{} = {} : {ty}  {:?}",
                i + 1,
                node.pipeline(),
                self.routes[i]
            )
            .unwrap();
            if let Op::Indexed(p) = &node.op
                && let Some(plan) = p.plan()
            {
                writeln!(out, "  {}", plan.explain().lines().nth(1).unwrap()).unwrap();
            }
            if let Op::Stage(stage) = node.op {
                let law = stage.law();
                writeln!(
                    out,
                    "  shape {}; {}; checked {}",
                    law.shape, law.state, law.failure
                )
                .unwrap();
            }
        }
        if self.routes.iter().any(|r| matches!(r, Route::Rank { .. })) {
            out.push_str(
                "Rank: bounded insertion for small k, partition for sparse prefixes, full sort near n.",
            );
        }
        out
    }
}

#[derive(Clone)]
pub(super) struct Moments {
    pub sums: Vec<i128>,
    pub bound: u128,
    pub valid: bool,
}
impl Moments {
    pub fn new(xs: &[i64], power: usize) -> Self {
        let mut s = Self {
            sums: vec![0; power + 1],
            bound: 1,
            valid: true,
        };
        for &x in xs {
            s.add(x, 1);
        }
        s
    }
    pub fn add(&mut self, x: i64, sign: i128) {
        self.bound = self.bound.max(x.unsigned_abs() as u128);
        let mut lane = sign;
        for (i, sum) in self.sums.iter_mut().enumerate() {
            if i != 0 {
                let Some(p) = lane.checked_mul(x as i128) else {
                    self.valid = false;
                    return;
                };
                lane = p;
            }
            let Some(t) = sum.checked_add(lane) else {
                self.valid = false;
                return;
            };
            *sum = t;
        }
    }
    pub fn read(&self, op: &Op) -> Option<i64> {
        if !self.valid {
            return None;
        }
        let n = usize::try_from(self.sums[0]).ok()?;
        match op {
            Op::Length => Some(n as i64),
            Op::Sum if self.bound * n as u128 <= i64::MAX as u128 => Some(self.sums[1] as i64),
            Op::Indexed(p) => {
                let plan = p.plan()?;
                if !plan.safe(n, self.bound) {
                    return None;
                }
                let sums = self.sums[..=plan.max_power]
                    .iter()
                    .map(|&x| x as i64)
                    .collect::<Vec<_>>();
                Some(plan.finish(&sums)[0])
            }
            _ => None,
        }
    }
}
