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
            if let Some(group) = plan.groups.get_mut(&node.source)
                && matches!(node.op, Op::Sum | Op::Length)
            {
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
            String::from("Composite graph: checked reference fallback; ordered real reductions\n");
        for (&id, group) in &self.groups {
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
            writeln!(
                out,
                "%{} = {} : {:?}  {:?}",
                i + 1,
                node.pipeline(),
                node.ty,
                self.routes[i]
            )
            .unwrap();
            if let Op::Indexed(p) = &node.op
                && let Some(plan) = p.plan()
            {
                writeln!(out, "  {}", plan.explain().lines().nth(1).unwrap()).unwrap();
            }
        }
        out.push_str(
            "Rank: bounded insertion for small k, partition for sparse prefixes, full sort near n.",
        );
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
