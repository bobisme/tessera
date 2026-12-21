//! Block arguments are SSA phi values. All branches pass their arguments
//! explicitly. The ABI is (input base, output base, rune-count function) -> status.
use super::Program;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    I,
    F,
    Bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct V(pub usize, pub Ty);
#[derive(Clone, Copy, Debug)]
pub enum Math {
    Add,
    Sub,
    Mul,
}
#[derive(Clone, Copy, Debug)]
pub enum Cmp {
    Lt,
    Le,
    Eq,
    Ne,
    Gt,
    Ge,
}
#[derive(Clone, Copy, Debug)]
pub enum Op {
    Int(i64),
    Real(f64),
    Math(Math, V, V),
    Overflow(V),
    NonFinite(V),
    Compare(Cmp, V, V),
    Select(V, V, V),
    Load(V, V),
    Store(V, V, V),
    RuneCount(V, V),
}
#[derive(Debug)]
pub struct Edge(pub usize, pub Vec<V>);
#[derive(Debug)]
pub enum End {
    Jump(Edge),
    Branch(V, Edge, Edge),
    Return(V),
}
#[derive(Default, Debug)]
pub struct Block {
    pub args: Vec<V>,
    pub ops: Vec<(V, Op)>,
    pub end: Option<End>,
}
#[derive(Debug)]
pub struct Ir {
    pub blocks: Vec<Block>,
    pub count: usize,
    pub inputs: usize,
    pub shape: Vec<usize>,
    pub real: bool,
    pub text: bool,
    pub sites: Vec<(usize, &'static str)>,
    current: usize,
    status: V,
}
// Error priority follows graph step, then lane. A fused reduction may overflow
// before an earlier graph operation fails on a later lane. Keep the lower key.
pub const OK: i64 = i64::MAX;
impl Ir {
    pub fn parse(source: &str, dims: &BTreeMap<String, usize>) -> Result<Self, String> {
        let p = Program::parse(source)?;
        let start = std::time::Instant::now();
        let mut ir = Ir {
            blocks: vec![],
            count: 0,
            inputs: 0,
            shape: vec![],
            real: false,
            text: false,
            sites: vec![],
            current: 0,
            status: V(0, Ty::I),
        };
        ir.block(&[Ty::I; 3]);
        ir.status = ir.int(OK);
        if !p.graph.contracts.is_empty() || !p.graph.helper_contracts.is_empty() {
            return Err("contracts outside trial".into());
        }
        if let Some(plan) = p.arrays {
            plan.trial(&mut ir, dims)?;
        } else if let Some(plan) = p.scalars {
            if !dims.is_empty() {
                return Err("unexpected dimensions".into());
            }
            plan.trial(&mut ir)?;
        } else {
            use crate::Op as G;
            if p.input.range.is_some() || p.graph.outputs.len() != 1 || p.graph.record_result {
                return Err("expected one unrefined reduction".into());
            }
            ir.inputs = match p.input.len {
                Some(n) if dims.is_empty() => n,
                None if dims.len() == 1 => *dims.get("n").ok_or("need n")?,
                _ => return Err("expected static length or n".into()),
            };
            if ir.inputs > crate::array_view::LIMIT {
                return Err("input too large".into());
            }
            let mut positive = false;
            let mut result = None;
            for (i, node) in p.graph.nodes.iter().enumerate() {
                if node.source != i || result.is_some() {
                    return Err("trial requires a single pipeline".into());
                }
                match node.op {
                    G::Positive => positive = true,
                    G::Sum | G::Length => {
                        let length = matches!(node.op, G::Length);
                        let site = ir.site(node.line, "sum");
                        let zero = ir.int(0);
                        result = Some(ir.fold(ir.inputs, zero, |b, index, acc| {
                            let x = b.load(index);
                            let mut term = if length { b.int(1) } else { x };
                            if positive {
                                let pass = b.cmp(Cmp::Gt, x, zero);
                                term = b.select(pass, term, zero);
                            }
                            b.checked(Math::Add, acc, term, site, index)
                        }));
                    }
                    _ => return Err("unsupported vector step".into()),
                }
            }
            if p.graph.outputs[0].1 != p.graph.nodes.len() {
                return Err("unsupported output".into());
            }
            let at = ir.int(0);
            ir.store(at, result.ok_or("expected a reduction")?);
        }
        ir.end(End::Return(ir.status));
        if std::env::var_os("TRIAL_TIMES").is_some() {
            eprintln!("lower {}", start.elapsed().as_nanos());
        }
        Ok(ir)
    }
    fn id(&mut self, t: Ty) -> V {
        let v = V(self.count, t);
        self.count += 1;
        v
    }
    fn block(&mut self, tys: &[Ty]) -> usize {
        let args = tys.iter().map(|&t| self.id(t)).collect();
        let i = self.blocks.len();
        self.blocks.push(Block {
            args,
            ..Default::default()
        });
        i
    }
    fn end(&mut self, e: End) {
        let check = |edge: &Edge| {
            assert!(
                self.blocks[edge.0]
                    .args
                    .iter()
                    .map(|v| v.1)
                    .eq(edge.1.iter().map(|v| v.1))
            )
        };
        match &e {
            End::Jump(a) => check(a),
            End::Branch(c, a, b) => {
                assert_eq!(c.1, Ty::Bool);
                check(a);
                check(b)
            }
            End::Return(x) => assert_eq!(x.1, Ty::I),
        }
        assert!(self.blocks[self.current].end.replace(e).is_none());
    }
    fn op(&mut self, t: Ty, op: Op) -> V {
        let v = self.id(t);
        self.blocks[self.current].ops.push((v, op));
        v
    }
    pub(super) fn int(&mut self, x: i64) -> V {
        self.op(Ty::I, Op::Int(x))
    }
    pub(super) fn real(&mut self, x: f64) -> V {
        self.op(Ty::F, Op::Real(x))
    }
    pub(super) fn load(&mut self, i: V) -> V {
        self.op(
            if self.real { Ty::F } else { Ty::I },
            Op::Load(V(0, Ty::I), i),
        )
    }
    pub(super) fn store(&mut self, i: V, x: V) {
        self.op(Ty::I, Op::Store(V(1, Ty::I), i, x));
    }
    pub(super) fn runes(&mut self) -> V {
        self.op(Ty::I, Op::RuneCount(V(2, Ty::I), V(0, Ty::I)))
    }
    pub(super) fn cmp(&mut self, c: Cmp, a: V, b: V) -> V {
        assert_eq!(a.1, b.1);
        self.op(Ty::Bool, Op::Compare(c, a, b))
    }
    fn select(&mut self, c: V, a: V, b: V) -> V {
        assert_eq!(a.1, b.1);
        self.op(a.1, Op::Select(c, a, b))
    }
    pub(super) fn index(&mut self, m: Math, a: V, b: V) -> V {
        self.op(Ty::I, Op::Math(m, a, b))
    }
    pub(super) fn site(&mut self, line: usize, what: &'static str) -> usize {
        self.sites.push((line, what));
        self.sites.len() - 1
    }
    pub(super) fn checked(&mut self, m: Math, a: V, b: V, site: usize, lane: V) -> V {
        assert_eq!(a.1, b.1);
        let value = self.op(a.1, Op::Math(m, a, b));
        let bad = self.op(
            Ty::Bool,
            if a.1 == Ty::F {
                Op::NonFinite(value)
            } else {
                Op::Overflow(value)
            },
        );
        // The first failure in a dot product wins, even if a later
        // multiplication fails after the accumulator already overflowed.
        let mat = self.sites[site].1 == "matmul";
        let tag = if mat && matches!(m, Math::Add) {
            1_i64 << 31
        } else {
            0
        };
        let base = self.int(((site as i64) << 32) | tag);
        let key = self.index(Math::Add, base, lane);
        let priority = if mat {
            self.int((((site + 1) as i64) << 32) - 1)
        } else {
            key
        };
        let earlier = self.cmp(Cmp::Lt, priority, self.status);
        let first = self.select(earlier, key, self.status);
        self.status = self.select(bad, first, self.status);
        value
    }
    pub(super) fn fold(&mut self, n: usize, init: V, body: impl FnOnce(&mut Self, V, V) -> V) -> V {
        let zero = self.int(0);
        let limit = self.int(n as i64);
        let head = self.block(&[Ty::I, init.1, Ty::I]);
        let work = self.block(&[]);
        self.end(End::Jump(Edge(head, vec![zero, init, self.status])));
        self.current = head;
        let [i, acc, status] = *self.blocks[head].args.as_slice() else {
            unreachable!()
        };
        self.status = status;
        let cond = self.cmp(Cmp::Lt, i, limit);
        self.current = work;
        let next = body(self, i, acc);
        let one = self.int(1);
        let j = self.index(Math::Add, i, one);
        self.end(End::Jump(Edge(head, vec![j, next, self.status])));
        let done = self.block(&[]);
        self.current = head;
        self.end(End::Branch(cond, Edge(work, vec![]), Edge(done, vec![])));
        self.current = done;
        self.status = status;
        acc
    }
    pub(super) fn branch(
        &mut self,
        c: V,
        mut arm: impl FnMut(&mut Self, usize) -> Result<V, String>,
    ) -> Result<V, String> {
        let start = self.status;
        let yes = self.block(&[]);
        let no = self.block(&[]);
        self.end(End::Branch(c, Edge(yes, vec![]), Edge(no, vec![])));
        self.current = yes;
        let a = arm(self, 0)?;
        let left = (self.current, self.status);
        self.status = start;
        self.current = no;
        let b = arm(self, 1)?;
        if a.1 != b.1 {
            return Err("mixed branches".into());
        }
        let join = self.block(&[a.1, Ty::I]);
        self.end(End::Jump(Edge(join, vec![b, self.status])));
        self.current = left.0;
        self.end(End::Jump(Edge(join, vec![a, left.1])));
        self.current = join;
        self.status = self.blocks[join].args[1];
        Ok(self.blocks[join].args[0])
    }
}
