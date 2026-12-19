// Shared with standalone builds. Offsets and allocation sizes are derived
// from checked extents, including the extent of a reduction on an empty axis.
use std::{collections::BTreeMap, fmt, rc::Rc};
type Bindings = BTreeMap<String, usize>;
type ResultOf<T> = Result<T, String>;
const LIMIT: usize = 16_777_216;

fn volume(d: &[usize]) -> ResultOf<usize> {
    let mut n = 1usize;
    for &k in d {
        n = n
            .checked_mul(k.max(1))
            .filter(|&v| v <= LIMIT)
            .ok_or("array exceeds element limit")?;
    }
    Ok(if d.contains(&0) { 0 } else { n })
}

fn resolve(axes: &[&str], env: &Bindings) -> ResultOf<Vec<usize>> {
    axes.iter()
        .map(|s| {
            s.parse()
                .ok()
                .or_else(|| env.get(*s).copied())
                .ok_or_else(|| format!("unbound dimension {s}"))
        })
        .collect()
}

fn bind(inputs: &[&[&str]], count: usize, bindings: &str) -> ResultOf<Bindings> {
    let mut env = Bindings::new();
    if !bindings.is_empty() {
        for pair in bindings.split(',') {
            let (k, v) = pair.split_once('=').ok_or("expected --dims m=2,n=3")?;
            if k.parse::<usize>().is_ok() || !inputs.iter().any(|d| d.contains(&k)) {
                return Err(format!("unknown dimension {k}"));
            }
            let v = v.parse().map_err(|_| format!("invalid dimension {k}"))?;
            if env.insert(k.to_owned(), v).is_some() {
                return Err(format!("duplicate dimension {k}"));
            }
        }
    }
    // Total input size is a sum of products. Solve for one remaining
    // symbol when this equation is linear with a unique natural solution.
    let mut missing = None;
    let (mut fixed, mut coeff) = (0usize, 0usize);
    for shape in inputs {
        let mut variable = false;
        let mut known = vec![];
        for &s in *shape {
            if let Some(k) = s.parse().ok().or_else(|| env.get(s).copied()) {
                known.push(k)
            } else {
                if variable || missing.is_some_and(|m| m != s) {
                    return Err("ambiguous shape: supply --dims name=value,...".into());
                }
                missing = Some(s);
                variable = true;
            }
        }
        let n = volume(&known)?;
        if variable { coeff += n } else { fixed += n }
    }
    if let Some(s) = missing {
        if coeff == 0 {
            return Err(format!("ambiguous empty shape: supply --dims {s}=..."));
        }
        if count < fixed || !(count - fixed).is_multiple_of(coeff) {
            return Err(format!("input length {count} cannot satisfy dimension {s}"));
        }
        env.insert(s.to_string(), (count - fixed) / coeff);
    }
    let expected = inputs
        .iter()
        .try_fold(0usize, |n, d| volume(&resolve(d, &env)?).map(|k| n + k))?;
    if count != expected {
        return Err(format!("expected {expected} elements, got {count}"));
    }
    Ok(env)
}

#[derive(Clone)]
struct Tensor {
    shape: Vec<usize>,
    strides: Vec<usize>,
    data: Rc<Vec<i64>>,
}

fn strides(d: &[usize]) -> Vec<usize> {
    let mut v = vec![1; d.len()];
    for i in (1..d.len()).rev() {
        v[i - 1] = v[i] * d[i];
    }
    v
}

// Signed 32-bit operands in the low halves of 64-bit lanes produce
// full-width products. Keep a 4 by 16 tile in registers for the entire dot.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
fn tile_product(a: &[i64], b: &[i64], dst: &mut [i64], k: usize, n: usize) {
    use std::arch::x86_64::*;
    for (lhs, rows) in a.chunks_exact(4 * k).zip(dst.chunks_exact_mut(4 * n)) {
        for j in (0..n).step_by(16) {
            let mut z = [[_mm512_setzero_si512(); 2]; 4];
            for (t, right) in b.chunks_exact(n).enumerate() {
                // n is divisible by 16, so these two loads stay in the row.
                let tile = &right[j..j + 16];
                let lo = unsafe { _mm512_loadu_si512(tile.as_ptr().cast()) };
                let hi = unsafe { _mm512_loadu_si512(tile[8..].as_ptr().cast()) };
                for h in 0..4 {
                    let x = _mm512_set1_epi64(lhs[h * k + t]);
                    z[h][0] = _mm512_add_epi64(z[h][0], _mm512_mul_epi32(x, lo));
                    z[h][1] = _mm512_add_epi64(z[h][1], _mm512_mul_epi32(x, hi));
                }
            }
            for (row, acc) in rows.chunks_exact_mut(n).zip(z) {
                let tile = &mut row[j..j + 16];
                unsafe {
                    _mm512_storeu_si512(tile.as_mut_ptr().cast(), acc[0]);
                    _mm512_storeu_si512(tile[8..].as_mut_ptr().cast(), acc[1]);
                }
            }
        }
    }
}
fn dense_product(a: &[i64], b: &[i64], dst: &mut [i64], k: usize, n: usize, _narrow: bool) {
    #[cfg(target_arch = "x86_64")]
    if _narrow
        && n.is_multiple_of(16)
        && a.len().is_multiple_of(4 * k)
        && is_x86_feature_detected!("avx512f")
    {
        return unsafe { tile_product(a, b, dst, k, n) };
    }
    for (lhs, out) in a.chunks_exact(k).zip(dst.chunks_exact_mut(n)) {
        for (&x, right) in lhs.iter().zip(b.chunks_exact(n)) {
            for (v, &y) in out.iter_mut().zip(right) {
                *v = v.wrapping_add(x.wrapping_mul(y));
            }
        }
    }
}
impl Tensor {
    fn new(shape: Vec<usize>, data: Vec<i64>) -> ResultOf<Self> {
        if volume(&shape)? != data.len() {
            return Err(format!(
                "shape {shape:?} incompatible with {} elements",
                data.len()
            ));
        }
        Ok(Self {
            strides: strides(&shape),
            shape,
            data: Rc::new(data),
        })
    }
    fn input(
        xs: &[i64],
        start: &mut usize,
        d: &[&str],
        env: &Bindings,
        range: Option<(i64, i64)>,
    ) -> ResultOf<Self> {
        let shape = resolve(d, env)?;
        let end = *start + volume(&shape)?;
        let slice = xs.get(*start..end).ok_or("missing array data")?;
        if let Some((l, h)) = range
            && slice.iter().any(|x| !(l..=h).contains(x))
        {
            return Err(format!("input outside [{l}, {h}]"));
        }
        *start = end;
        Self::new(shape, slice.to_vec())
    }
    fn offset(&self, mut i: usize) -> usize {
        let mut off = 0;
        for (&k, &step) in self.shape.iter().zip(&self.strides).rev() {
            off += i % k * step;
            i /= k;
        }
        off
    }
    fn values(&self) -> impl Iterator<Item = i64> + '_ {
        let dense = self.strides == strides(&self.shape);
        (0..self.data.len()).map(move |i| self.data[if dense { i } else { self.offset(i) }])
    }
    fn reshape(&self, d: Vec<usize>) -> ResultOf<Self> {
        if volume(&d)? != self.data.len() {
            return Err("reshape changes element count".into());
        }
        if self.strides == strides(&self.shape) {
            Ok(Self {
                strides: strides(&d),
                shape: d,
                data: self.data.clone(),
            })
        } else {
            Self::new(d, self.values().collect())
        }
    }
    fn reshape_named(&self, axes: &[&str], env: &Bindings) -> ResultOf<Self> {
        let mut d = resolve(
            &axes
                .iter()
                .map(|&s| if s == "_" { "1" } else { s })
                .collect::<Vec<_>>(),
            env,
        )?;
        if let Some(i) = axes.iter().position(|&s| s == "_") {
            let divisor = volume(&d)?;
            if divisor == 0 || !self.data.len().is_multiple_of(divisor) {
                return Err("cannot infer reshape dimension".into());
            }
            d[i] = self.data.len() / divisor;
        }
        self.reshape(d)
    }
    fn swap(&self, a: usize, b: usize, fast: bool) -> ResultOf<Self> {
        let mut out = self.clone();
        out.shape.swap(a, b);
        out.strides.swap(a, b);
        if fast {
            Ok(out)
        } else {
            Self::new(out.shape.clone(), out.values().collect())
        }
    }
    fn unary(&self, op: &str) -> ResultOf<Self> {
        let vals = self.values().map(|v| match op {
            "abs" => v.checked_abs(),
            "sign" => Some(v.signum()),
            _ => unreachable!(),
        });
        Self::new(
            self.shape.clone(),
            vals.collect::<Option<_>>()
                .ok_or("absolute value overflow")?,
        )
    }
    fn binary(&self, r: &Self, op: &str) -> ResultOf<Self> {
        let rank = self.shape.len().max(r.shape.len());
        let mut d = vec![1; rank];
        let mut views = [self.clone(), r.clone()];
        for v in &mut views {
            let pad = rank - v.shape.len();
            let mut steps = vec![0; rank];
            for (j, &k) in v.shape.iter().enumerate() {
                if k == 1 {
                    continue;
                }
                let i = j + pad;
                if d[i] != 1 && d[i] != k {
                    return Err("broadcast mismatch".into());
                }
                d[i] = k;
                steps[i] = v.strides[j];
            }
            v.strides = steps;
        }
        let n = volume(&d)?;
        let dense = views
            .each_ref()
            .map(|v| v.shape == d && v.strides == strides(&d));
        for v in &mut views {
            v.shape = d.clone()
        }
        let get = |j: usize, i| views[j].data[if dense[j] { i } else { views[j].offset(i) }];
        let vals = (0..n).map(|i| {
            let (a, b) = (get(0, i), get(1, i));
            match op {
                "+" => a.checked_add(b),
                "-" => a.checked_sub(b),
                "*" => a.checked_mul(b),
                _ => unreachable!(),
            }
        });
        Self::new(
            d,
            vals.collect::<Option<_>>().ok_or("elementwise overflow")?,
        )
    }
    fn sum(&self) -> ResultOf<Self> {
        let s = self
            .values()
            .try_fold(0i64, i64::checked_add)
            .ok_or("sum overflow")?;
        Self::new(vec![], vec![s])
    }
    fn reduce(&self, axis: usize, fast: bool) -> ResultOf<Self> {
        let mut d = self.shape.clone();
        let k = d.remove(axis);
        let mut steps = self.strides.clone();
        let stride = steps.remove(axis);
        let n = volume(&d)?;
        let mut out = vec![0i64; n];
        if fast && self.strides == strides(&self.shape) && k > 0 && n > 0 {
            let inner = volume(&self.shape[axis + 1..])?;
            for (block, acc) in self
                .data
                .chunks_exact(k * inner)
                .zip(out.chunks_exact_mut(inner))
            {
                for row in block.chunks_exact(inner) {
                    for (v, &x) in acc.iter_mut().zip(row) {
                        *v = v.checked_add(x).ok_or("axis sum overflow")?;
                    }
                }
            }
        } else if k > 0 {
            let view = Self {
                shape: d.clone(),
                strides: steps,
                data: self.data.clone(),
            };
            for (i, v) in out.iter_mut().enumerate() {
                let base = view.offset(i);
                for j in 0..k {
                    *v = v
                        .checked_add(self.data[base + j * stride])
                        .ok_or("axis sum overflow")?;
                }
            }
        }
        Self::new(d, out)
    }
    fn matmul(&self, r: &Self, fast: bool) -> ResultOf<Self> {
        let a = self.shape.len() - 2;
        if r.shape.len() != a + 2
            || self.shape[..a] != r.shape[..a]
            || self.shape[a + 1] != r.shape[a]
        {
            return Err("matmul dimension mismatch".into());
        }
        let (m, k, n) = (self.shape[a], self.shape[a + 1], r.shape[a + 1]);
        let mut d = self.shape.clone();
        d[a + 1] = n;
        let mut out = vec![0i64; volume(&d)?];
        if out.is_empty() || k == 0 {
            return Self::new(d, out);
        }
        let bound = |v: &Self| v.data.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0) as u128;
        let (lmax, rmax) = if fast {
            (bound(self), bound(r))
        } else {
            (0, 0)
        };
        let bounded =
            fast && lmax.saturating_mul(rmax).saturating_mul(k as u128) <= i64::MAX as u128;
        for batch in 0..volume(&d[..a])? {
            let left = self.offset(batch * m * k);
            let right = r.offset(batch * k * n);
            if bounded && self.strides[a..] == [k, 1] && r.strides[a..] == [n, 1] && m >= 4 {
                dense_product(
                    &self.data[left..left + m * k],
                    &r.data[right..right + k * n],
                    &mut out[batch * m * n..(batch + 1) * m * n],
                    k,
                    n,
                    lmax.max(rmax) <= i32::MAX as u128,
                );
                continue;
            }
            for i in 0..m {
                let row = left + i * self.strides[a];
                let start = (batch * m + i) * n;
                let dst = &mut out[start..start + n];
                if bounded && r.strides[a + 1] == 1 {
                    for t in 0..k {
                        let x = self.data[row + t * self.strides[a + 1]];
                        let base = right + t * r.strides[a];
                        for (v, &y) in dst.iter_mut().zip(&r.data[base..base + n]) {
                            *v = v.wrapping_add(x.wrapping_mul(y));
                        }
                    }
                } else {
                    for (j, v) in dst.iter_mut().enumerate() {
                        for t in 0..k {
                            let x = self.data[row + t * self.strides[a + 1]];
                            let y = r.data[right + t * r.strides[a] + j * r.strides[a + 1]];
                            *v = v
                                .checked_add(x.checked_mul(y).ok_or("matmul product overflow")?)
                                .ok_or("matmul sum overflow")?;
                        }
                    }
                }
            }
        }
        Self::new(d, out)
    }
}
impl fmt::Display for Tensor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn show(v: &Tensor, f: &mut fmt::Formatter<'_>, axis: usize, at: usize) -> fmt::Result {
            if axis == v.shape.len() {
                return write!(f, "{}", v.data[at]);
            }
            f.write_str("[")?;
            for i in 0..v.shape[axis] {
                if i > 0 {
                    f.write_str(", ")?
                }
                show(v, f, axis + 1, at + i * v.strides[axis])?;
            }
            f.write_str("]")
        }
        if self.data.is_empty() {
            return f.write_str("[]");
        }
        show(self, f, 0, 0)
    }
}
