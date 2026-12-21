// First-order reverse program shared by interpreted and standalone kernels.
// Adjoints always use logical row-major offsets, even for strided primals.
use array_view::strides;

#[derive(Debug, Clone, Copy)]
enum Rule<'a> {
    Input,
    Constant,
    Gradient,
    Embedding(usize),
    CrossEntropy(usize),
    Causal,
    Unary(&'a str),
    Binary(&'a str, usize),
    Sum,
    Reduce(usize),
    Reshape,
    Swap(usize, usize),
    Slice(usize, usize),
    Normalize(usize, bool),
    Product(usize),
    Attention(usize, usize),
    Contract(&'a str, Option<(usize, &'a str)>, &'a str),
}
impl Rule<'_> {
    fn sources(self, x: usize) -> [Option<usize>; 3] {
        use Rule::*;
        match self {
            Input | Constant => [None; 3],
            Attention(k, v) => [Some(x), Some(k), Some(v)],
            Product(y) | Binary(_, y) | Contract(_, Some((y, _)), _) => [Some(x), Some(y), None],
            _ => [Some(x), None, None],
        }
    }
}

struct Adjoints<'a> {
    // Tied input edges accumulate directly into one buffer, preserving the
    // reverse traversal's addition order and rounding.
    input_roots: &'a [usize],
    single: bool,
    active: Vec<bool>,
    data: Vec<Option<Vec<f64>>>,
    fast: bool,
}
impl Adjoints<'_> {
    fn root(&self, id: usize) -> usize {
        self.input_roots.get(id).copied().unwrap_or(id)
    }

    fn add(&mut self, id: usize, i: usize, x: f64) -> TensorResult<()> {
        if self.active[id] {
            let id = self.root(id);
            let slot = &mut self.data[id].as_mut().unwrap()[i];
            let sum = if self.single {
                (*slot as f32 + x as f32) as f64
            } else {
                *slot + x
            };
            *slot = finite(sum).ok_or_else(|| TensorFailure::arithmetic("non-finite gradient"))?;
        }
        Ok(())
    }
    fn get<T: Element>(&self, id: usize, x: &Tensor<T>) -> TensorResult<Tensor<T>> {
        let data = match &self.data[self.root(id)] {
            Some(v) => v.iter().copied().map(T::from_real).collect(),
            None => vec![T::default(); x.len()],
        };
        Tensor::new(x.shape.clone(), data)
    }
}

impl<'a> Adjoints<'a> {
    fn seed<T: Element>(
        slots: &[&Tensor<T>],
        loss: usize,
        active: Vec<bool>,
        fast: bool,
        input_roots: &'a [usize],
    ) -> Self {
        let mut adj = Self {
            input_roots,
            single: T::NAME == "F32",
            active,
            fast,
            data: vec![None; slots.len()],
        };
        let root = adj.root(loss);
        adj.data[root] = Some(vec![1.]);
        adj
    }

    #[inline]
    fn pull_step<T: Element>(
        &mut self,
        slots: &[&Tensor<T>],
        src: usize,
        dst: usize,
        op: Rule<'_>,
        trace: Option<(&mut String, usize)>,
    ) -> TensorResult<()> {
        let Some(g) = self.data[dst].take() else {
            return Ok(());
        };
        if let Some((text, loss)) = trace {
            text.push_str(&format!(
                "  d%{loss}/d%{dst} : Real{:?} = {g:?} ({op:?})\n",
                slots[dst].shape
            ));
        }
        for j in op.sources(src).into_iter().flatten() {
            if self.active[j] {
                let j = self.root(j);
                self.data[j].get_or_insert_with(|| vec![0.; slots[j].len()]);
            }
        }
        self.pull(slots, src, dst, op, &g)
    }
}
fn reverse<T: Element>(
    slots: &[&Tensor<T>],
    targets: &[usize],
    rules: &[(usize, usize, Rule<'_>)],
    fast: bool,
    trace: Option<&mut String>,
) -> TensorResult<Adjoints<'static>> {
    reverse_with_ties(slots, targets, rules, fast, trace, &[])
}

fn reverse_with_ties<'a, T: Element>(
    slots: &[&Tensor<T>],
    targets: &[usize],
    rules: &[(usize, usize, Rule<'_>)],
    fast: bool,
    mut trace: Option<&mut String>,
    input_roots: &'a [usize],
) -> TensorResult<Adjoints<'a>> {
    let loss = rules.len();
    let mut active = vec![false; slots.len()];
    for &id in targets {
        active[id] = true;
    }
    for (i, &(src, _, op)) in rules.iter().enumerate() {
        active[i + 1] |= op.sources(src).into_iter().flatten().any(|j| active[j]);
    }
    let mut adj = Adjoints::seed(slots, loss, active, fast, input_roots);
    for (i, &(src, line, op)) in rules.iter().enumerate().rev() {
        let dst = i + 1;
        if !adj.active[dst] || matches!(op, Rule::Input) {
            continue;
        }
        adj.pull_step(
            slots,
            src,
            dst,
            op,
            trace.as_deref_mut().map(|text| (text, loss)),
        )
        .map_err(|failure| TensorFailure::Backward {
            slot: dst,
            line,
            failure: Box::new(failure),
        })?;
    }
    Ok(adj)
}
impl<T: Element> Tensor<T> {
    fn primal(&self, i: usize) -> f64 {
        self.data[self.offset(i)].real()
    }
    fn reader(&self) -> impl Fn(usize) -> f64 + '_ {
        move |i| self.primal(i)
    }
}

// Map a broadcast output index back to an operand, summing repeated
// contributions in the same order that the output is traversed.
fn broadcast_index(mut i: usize, out: &[usize], arg: &[usize]) -> usize {
    let (mut pos, mut stride) = (0, 1);
    for (&n, &m) in out.iter().rev().zip(arg.iter().rev()) {
        if m != 1 {
            pos += i % n * stride;
        }
        stride *= m;
        i /= n;
    }
    pos
}
impl Adjoints<'_> {
    #[inline]
    fn pull<T: Element>(
        &mut self,
        slots: &[&Tensor<T>],
        a: usize,
        dst: usize,
        op: Rule<'_>,
        g: &[f64],
    ) -> TensorResult<()> {
        use Rule::*;
        let (x, y) = (slots[a], slots[dst]);
        match op {
            Input | Constant => (),
            Gradient => return Err(TensorFailure::UnsupportedDerivative),
            Embedding(ids) => {
                for (r, id) in slots[ids].values().enumerate() {
                    let row = token(id.real(), x.shape[0])?;
                    for j in 0..x.shape[1] {
                        self.add(a, row * x.shape[1] + j, g[r * x.shape[1] + j])?;
                    }
                }
            }
            CrossEntropy(ids) => {
                for (r, &v) in g.iter().enumerate() {
                    let width = x.shape[1];
                    let label = token(slots[ids].primal(r), width)?;
                    let (p, _, _) = x.probabilities(r, width)?;
                    for (j, prob) in p.into_iter().enumerate() {
                        self.add(
                            a,
                            r * width + j,
                            (v as f32 * (prob - if j == label { 1. } else { 0. })) as f64,
                        )?;
                    }
                }
            }
            Normalize(1, true) if self.single => {
                let width = x.shape[1];
                for (r, row) in g.chunks_exact(width).enumerate() {
                    let (norm, inv) = x.layer32(r)?;
                    let (mut sum, mut dot) = (0f32, 0f32);
                    for (&v, &z) in row.iter().zip(&norm) {
                        sum += v as f32;
                        dot += z * v as f32;
                    }
                    for (j, (&v, &z)) in row.iter().zip(&norm).enumerate() {
                        let dx = (v as f32 - sum / width as f32 - z * (dot / width as f32)) * inv;
                        self.add(a, r * width + j, dx as f64)?;
                    }
                }
            }
            Causal | Normalize(1, false) if self.single => {
                let width = *x.shape.last().unwrap();
                for r in 0..volume_checked(&x.shape[..x.shape.len() - 1])? {
                    let start = r * width;
                    let mut dot = 0f32;
                    let visible = if matches!(op, Causal) {
                        r % width + 1
                    } else {
                        width
                    };
                    let prefix = &g[start..start + visible];
                    for (j, &v) in prefix.iter().enumerate() {
                        dot += y.primal(start + j) as f32 * v as f32;
                    }
                    for (j, &v) in prefix.iter().enumerate() {
                        self.add(
                            a,
                            start + j,
                            (y.primal(start + j) as f32 * (v as f32 - dot)) as f64,
                        )?;
                    }
                }
            }
            Causal => unreachable!(),
            Sum => {
                for i in 0..x.len() {
                    self.add(a, i, g[0])?
                }
            }
            Reshape => {
                for (i, &v) in g.iter().enumerate() {
                    self.add(a, i, v)?
                }
            }
            Swap(i, j) => {
                let mut s = strides(&x.shape);
                s.swap(i, j);
                for (n, &v) in g.iter().enumerate() {
                    let mut t = n;
                    let mut pos = 0;
                    for (&k, &step) in y.shape.iter().zip(&s).rev() {
                        pos += t % k * step;
                        t /= k;
                    }
                    self.add(a, pos, v)?;
                }
            }
            Slice(axis, start) => {
                if !g.is_empty() {
                    let inner = volume_checked(&x.shape[axis + 1..])?;
                    let block = y.shape[axis] * inner;
                    for (i, &v) in g.iter().enumerate() {
                        self.add(
                            a,
                            (i / block * x.shape[axis] + start) * inner + i % block,
                            v,
                        )?;
                    }
                }
            }
            Reduce(i) => {
                let inner = volume_checked(&x.shape[i + 1..])?;
                for j in 0..x.len() {
                    self.add(a, j, g[j / (inner * x.shape[i]) * inner + j % inner])?
                }
            }
            Unary(name) => {
                for (i, &v) in g.iter().enumerate() {
                    let u = x.primal(i);
                    let dx = match name {
                        "exp" => v * y.primal(i),
                        "sqrt" if u != 0. => v / (2. * y.primal(i)),
                        "abs" if u != 0. => v * u.signum(),
                        "sign" if u != 0. => 0.,
                        _ => {
                            return Err(TensorFailure::arithmetic(format!(
                                "{name} derivative undefined at zero"
                            )));
                        }
                    };
                    self.add(a, i, dx)?;
                }
            }
            Binary(name, b) => {
                let r = slots[b];
                for (i, &v) in g.iter().enumerate() {
                    let j = broadcast_index(i, &y.shape, &x.shape);
                    let k = broadcast_index(i, &y.shape, &r.shape);
                    let (dx, dr) = match name {
                        "+" => (v, v),
                        "-" => (v, -v),
                        "*" => (v * r.primal(k), v * x.primal(j)),
                        "/" if self.single => (
                            (v as f32 / r.primal(k) as f32) as f64,
                            (-v as f32 * y.primal(i) as f32 / r.primal(k) as f32) as f64,
                        ),
                        "/" => (v / r.primal(k), -v * y.primal(i) / r.primal(k)),
                        _ => unreachable!(),
                    };
                    self.add(a, j, dx)?;
                    self.add(b, k, dr)?;
                }
            }
            Normalize(axis, layer) => {
                let n = x.shape[axis];
                let inner = volume_checked(&x.shape[axis + 1..])?;
                if g.is_empty() {
                    return Ok(());
                }
                let mut row = vec![0.; n];
                for base in (0..g.len()).step_by(inner * n) {
                    for j in 0..inner {
                        let index = |i: usize| base + i * inner + j;
                        let (mut sum, mut dot) = (0., 0.);
                        for (i, r) in row.iter_mut().enumerate() {
                            let k = index(i);
                            if layer {
                                *r = x.primal(k);
                                sum += g[k];
                            }
                            dot += y.primal(k) * g[k];
                        }
                        let inv = if layer { layer_norm(&mut row) } else { 1. };
                        for i in 0..n {
                            let k = index(i);
                            let z = y.primal(k);
                            let dx = if layer {
                                inv * (g[k] - sum / n as f64 - z * (dot / n as f64))
                            } else {
                                z * (g[k] - dot)
                            };
                            self.add(a, k, dx)?;
                        }
                    }
                }
            }
            Product(b) => {
                let r = slots[b];
                let h = x.shape.len() - 2;
                let grad = Tensor::new(
                    y.shape.clone(),
                    g.iter().copied().map(T::from_real).collect(),
                )?;
                if self.active[a] {
                    let dx = grad.matmul(&r.swap(h, h + 1, self.fast)?, self.fast)?;
                    for (i, v) in dx.values().enumerate() {
                        self.add(a, i, v.real())?
                    }
                }
                if self.active[b] {
                    let dr = x.swap(h, h + 1, self.fast)?.matmul(&grad, self.fast)?;
                    for (i, v) in dr.values().enumerate() {
                        self.add(b, i, v.real())?
                    }
                }
            }
            Contract(left, right, out) => {
                let mut labels = vec![left];
                let mut shapes = vec![x.shape.as_slice()];
                if let Some((b, s)) = right {
                    labels.push(s);
                    shapes.push(&slots[b].shape);
                }
                let (keys, d) = layout(&labels, &shapes, out)?;
                let mut steps = vec![[0; 2]; d.len()];
                for (j, (s, shape)) in labels.iter().zip(shapes).enumerate() {
                    for (c, step) in s.bytes().zip(strides(shape)) {
                        steps[keys.iter().position(|&k| k == c).unwrap()][j] += step;
                    }
                }
                if g.is_empty() || d.contains(&0) {
                    return Ok(());
                }
                let terms = volume_checked(&d[out.len()..])?;
                let mut coord = vec![0; d.len()];
                let mut pos = [0; 2];
                let read_left = x.reader();
                let read_right = right.map(|(b, _)| (b, slots[b].reader()));
                for &v in g {
                    for _ in 0..terms {
                        if let Some((b, read)) = &read_right {
                            self.add(a, pos[0], v * read(pos[1]))?;
                            self.add(*b, pos[1], v * read_left(pos[0]))?;
                        } else {
                            self.add(a, pos[0], v)?
                        }
                        advance(&mut coord, &d, &steps, &mut pos);
                    }
                }
            }
            Attention(k, v) => self.attention(slots, [a, k, v], g)?,
        }
        Ok(())
    }
    // Recompute one probability row per query. Never retain the full
    // query-by-key matrix; score and probability adjoints reuse scratch.
    fn attention<T: Element>(
        &mut self,
        slots: &[&Tensor<T>],
        ids: [usize; 3],
        g: &[f64],
    ) -> TensorResult<()> {
        if g.is_empty() {
            return Ok(());
        }
        let [a, k, v] = ids;
        let [q, key, value] = ids.map(|id| slots[id]);
        let h = q.shape.len() - 2;
        let (m, d, n, w) = (q.shape[h], q.shape[h + 1], key.shape[h], value.shape[h + 1]);
        let scale = (d as f64).sqrt();
        let mut p = vec![0.; n];
        let mut dp = vec![0.; n];
        let (query, key, value) = (q.reader(), key.reader(), value.reader());
        let scores_needed = self.active[a] || self.active[k];
        for (i, row) in g.chunks_exact(w).enumerate() {
            let base = i / m * n;
            for (j, s) in p.iter_mut().enumerate() {
                *s = (0..d).fold(0., |z, t| z + query(i * d + t) * key((base + j) * d + t)) / scale;
            }
            softmax(&mut p);
            let mut dot = 0.;
            for j in 0..n {
                dp[j] = 0.;
                for (t, &dy) in row.iter().enumerate() {
                    let at = (base + j) * w + t;
                    self.add(v, at, p[j] * dy)?;
                    if scores_needed {
                        dp[j] += dy * value(at);
                    }
                }
                dot += dp[j] * p[j];
            }
            if !scores_needed {
                continue;
            }
            for j in 0..n {
                let ds = p[j] * (dp[j] - dot) / scale;
                for t in 0..d {
                    let (u, z) = (i * d + t, (base + j) * d + t);
                    self.add(a, u, ds * key(z))?;
                    self.add(k, z, ds * query(u))?;
                }
            }
        }
        Ok(())
    }
}
