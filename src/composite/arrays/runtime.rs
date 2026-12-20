// Shared with standalone builds. Offsets and allocation sizes are derived
// from checked extents, including the extent of a reduction on an empty axis.
use std::{collections::BTreeMap, fmt, rc::Rc};
type Bindings = BTreeMap<String, usize>;
type ResultOf<T> = Result<T, String>;
const LIMIT: usize = 16_777_216;

fn guard_extents(left: usize, right: usize, detail: &str) -> ResultOf<()> {
    if left != right {
        return Err(format!("{detail}: {left} conflicts with {right}"));
    }
    Ok(())
}

#[derive(Debug)]
enum TensorFailure {
    Overflow,
    Limit(usize),
    Arithmetic(String),
    Bounds(&'static str),
    Invalid(String),
}

impl fmt::Display for TensorFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow | Self::Limit(_) => f.write_str("array exceeds element limit"),
            Self::Arithmetic(message) | Self::Invalid(message) => f.write_str(message),
            Self::Bounds(message) => f.write_str(message),
        }
    }
}

impl From<String> for TensorFailure {
    fn from(message: String) -> Self {
        Self::Invalid(message)
    }
}

impl From<&str> for TensorFailure {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

fn volume_checked(d: &[usize]) -> Result<usize, TensorFailure> {
    let mut n = 1usize;
    for &k in d {
        n = n.checked_mul(k.max(1)).ok_or(TensorFailure::Overflow)?;
        if n > LIMIT {
            return Err(TensorFailure::Limit(n));
        }
    }
    Ok(if d.contains(&0) { 0 } else { n })
}

fn volume(d: &[usize]) -> ResultOf<usize> {
    volume_checked(d).map_err(|failure| failure.to_string())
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

#[allow(dead_code)] // Called by generated code.
fn bind(inputs: &[&[&str]], count: usize, bindings: &str) -> ResultOf<Bindings> {
    bind_checked(inputs, count, bindings).map_err(|failure| failure.to_string())
}

fn bind_checked(
    inputs: &[&[&str]],
    count: usize,
    bindings: &str,
) -> Result<Bindings, TensorFailure> {
    let mut env = Bindings::new();
    if !bindings.is_empty() {
        for pair in bindings.split(',') {
            let (k, v) = pair.split_once('=').ok_or("expected --dims m=2,n=3")?;
            if k.parse::<usize>().is_ok() || !inputs.iter().any(|d| d.contains(&k)) {
                return Err(format!("unknown dimension {k}").into());
            }
            let v = v.parse().map_err(|_| format!("invalid dimension {k}"))?;
            if env.insert(k.to_owned(), v).is_some() {
                return Err(format!("duplicate dimension {k}").into());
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
        let n = volume_checked(&known)?;
        if variable { coeff += n } else { fixed += n }
    }
    if let Some(s) = missing {
        if coeff == 0 {
            return Err(format!("ambiguous empty shape: supply --dims {s}=...").into());
        }
        if count < fixed || !(count - fixed).is_multiple_of(coeff) {
            return Err(format!("input length {count} cannot satisfy dimension {s}").into());
        }
        env.insert(s.to_string(), (count - fixed) / coeff);
    }
    let expected = inputs.iter().try_fold(0usize, |n, d| {
        volume_checked(&resolve(d, &env)?).map(|k| n + k)
    })?;
    if count != expected {
        return Err(format!("expected {expected} elements, got {count}").into());
    }
    Ok(env)
}

#[derive(Clone)]
struct Tensor<T> {
    shape: Vec<usize>,
    strides: Vec<usize>,
    data: Rc<Vec<T>>,
}

trait Element: Copy + Default + fmt::Display {
    // Only reachable after the planner checks for a Real signature.
    fn from_real(_: f64) -> Self {
        unreachable!("Real operation on integer array")
    }
    fn real(self) -> f64 {
        unreachable!("Real operation on integer array")
    }
    const NAME: &'static str;
    fn from_length(n: usize) -> Self;
    fn validate(xs: &[Self], range: Option<(i64, i64)>) -> ResultOf<()>;
    fn checked_add(self, b: Self) -> Option<Self>;
    fn checked_sub(self, b: Self) -> Option<Self>;
    fn checked_mul(self, b: Self) -> Option<Self>;
    fn divide(self, b: Self) -> Option<Self> {
        finite(self.real() / b.real()).map(Self::from_real)
    }
    fn root(self) -> Option<Self> {
        finite(self.real().sqrt()).map(Self::from_real)
    }
    fn checked_abs(self) -> Option<Self>;
    fn signum(self) -> Self;
    fn product(a: &Tensor<Self>, b: &Tensor<Self>, fast: bool) -> ResultOf<Tensor<Self>>;
}
impl Element for i64 {
    const NAME: &'static str = "Int";
    fn from_length(n: usize) -> Self {
        n as i64
    }
    fn validate(xs: &[Self], range: Option<(i64, i64)>) -> ResultOf<()> {
        if let Some((l, h)) = range
            && xs.iter().any(|x| !(l..=h).contains(x))
        {
            return Err(format!("input outside [{l}, {h}]"));
        }
        Ok(())
    }
    fn checked_add(self, b: Self) -> Option<Self> {
        self.checked_add(b)
    }
    fn checked_sub(self, b: Self) -> Option<Self> {
        self.checked_sub(b)
    }
    fn checked_mul(self, b: Self) -> Option<Self> {
        self.checked_mul(b)
    }
    fn checked_abs(self) -> Option<Self> {
        self.checked_abs()
    }
    fn signum(self) -> Self {
        self.signum()
    }
    fn product(a: &Tensor<Self>, b: &Tensor<Self>, fast: bool) -> ResultOf<Tensor<Self>> {
        a.integer_product(b, fast)
    }
}
fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}
fn finite32(x: f32) -> Option<f32> {
    x.is_finite().then_some(x)
}
fn token(x: f64, limit: usize) -> ResultOf<usize> {
    if x.fract() != 0. || x < 0. || x >= limit as f64 {
        return Err("invalid token ID".into());
    }
    Ok(x as usize)
}
impl<T: Element> Tensor<T> {
    fn embedding(&self, ids: &Self) -> ResultOf<Self> {
        let width = self.shape[1];
        let shape = vec![ids.data.len(), width];
        let mut data = Vec::with_capacity(volume(&shape)?);
        for id in ids.values() {
            let row = token(id.real(), self.shape[0])?;
            for j in 0..width {
                data.push(self.data[self.offset(row * width + j)])
            }
        }
        Self::new(shape, data)
    }
    fn probabilities(&self, row: usize, len: usize) -> ResultOf<(Vec<f32>, f32, f32)> {
        let start = row * self.shape.last().unwrap();
        let mut p = (0..len)
            .map(|j| self.data[self.offset(start + j)].real() as f32)
            .collect::<Vec<_>>();
        let max = p
            .iter()
            .copied()
            .reduce(f32::max)
            .ok_or("empty class axis")?;
        let mut total = 0f32;
        for x in &mut p {
            *x = (*x - max).exp();
            total += *x;
        }
        for x in &mut p {
            *x /= total;
        }
        Ok((p, max, total.ln()))
    }
    fn row_loss(&self, labels: Option<&Self>) -> ResultOf<Self> {
        let (dims, last) = self.shape.split_at(self.shape.len() - 1);
        let (rows, width) = (volume(dims)?, last[0]);
        let shape = if labels.is_some() {
            vec![rows]
        } else {
            self.shape.clone()
        };
        let mut data = vec![T::default(); volume(&shape)?];
        for r in 0..rows {
            if let Some(ids) = labels {
                let label = token(ids.data[ids.offset(r)].real(), width)?;
                let (_, max, log) = self.probabilities(r, width)?;
                let value = max - self.data[self.offset(r * width + label)].real() as f32 + log;
                data[r] = T::from_real(finite32(value).ok_or("non-finite cross entropy")? as f64);
            } else {
                let (p, _, _) = self.probabilities(r, r % width + 1)?;
                for (j, x) in p.into_iter().enumerate() {
                    data[r * width + j] = T::from_real(x as f64)
                }
            }
        }
        Self::new(shape, data)
    }
}
impl Element for f32 {
    const NAME: &'static str = "F32";
    fn from_length(n: usize) -> Self {
        n as f32
    }
    fn from_real(x: f64) -> Self {
        x as f32
    }
    fn real(self) -> f64 {
        self as f64
    }
    fn validate(xs: &[Self], _: Option<(i64, i64)>) -> ResultOf<()> {
        if xs.iter().all(|x| x.is_finite()) {
            Ok(())
        } else {
            Err("non-finite F32 input".into())
        }
    }
    fn checked_add(self, b: Self) -> Option<Self> {
        finite32(self + b)
    }
    fn checked_sub(self, b: Self) -> Option<Self> {
        finite32(self - b)
    }
    fn checked_mul(self, b: Self) -> Option<Self> {
        finite32(self * b)
    }
    fn divide(self, b: Self) -> Option<Self> {
        finite32(self / b)
    }
    fn root(self) -> Option<Self> {
        finite32(self.sqrt())
    }
    fn checked_abs(self) -> Option<Self> {
        Some(self.abs())
    }
    fn signum(self) -> Self {
        if self == 0. { 0. } else { self.signum() }
    }
    fn product(a: &Tensor<Self>, b: &Tensor<Self>, _: bool) -> ResultOf<Tensor<Self>> {
        let h = a.shape.len() - 2;
        let (m, k, n) = (a.shape[h], a.shape[h + 1], b.shape[h + 1]);
        let mut shape = a.shape.clone();
        shape[h + 1] = n;
        let mut data = vec![0.; volume(&shape)?];
        if k > 0 {
            for (p, x) in data.iter_mut().enumerate() {
                let batch = p / (m * n);
                let left = a.offset(p / n * k);
                let right = b.offset(batch * k * n + p % n);
                for j in 0..k {
                    *x += a.data[left + j * a.strides[h + 1]] * b.data[right + j * b.strides[h]];
                }
                if !x.is_finite() {
                    return Err("non-finite matrix product".into());
                }
            }
        }
        Tensor::new(shape, data)
    }
}
impl Element for f64 {
    fn from_real(x: f64) -> Self {
        x
    }
    fn real(self) -> f64 {
        self
    }
    const NAME: &'static str = "Real";
    fn from_length(n: usize) -> Self {
        n as f64
    }
    fn validate(xs: &[Self], _: Option<(i64, i64)>) -> ResultOf<()> {
        if xs.iter().all(|x| x.is_finite()) {
            Ok(())
        } else {
            Err("non-finite Real input".into())
        }
    }
    fn checked_add(self, b: Self) -> Option<Self> {
        finite(self + b)
    }
    fn checked_sub(self, b: Self) -> Option<Self> {
        finite(self - b)
    }
    fn checked_mul(self, b: Self) -> Option<Self> {
        finite(self * b)
    }
    fn checked_abs(self) -> Option<Self> {
        Some(self.abs())
    }
    fn signum(self) -> Self {
        if self == 0.0 { 0.0 } else { self.signum() }
    }
    fn product(a: &Tensor<Self>, b: &Tensor<Self>, fast: bool) -> ResultOf<Tensor<Self>> {
        let axis = a.shape.len() - 2;
        let (m, k, n) = (a.shape[axis], a.shape[axis + 1], b.shape[axis + 1]);
        let mut d = a.shape.clone();
        d[axis + 1] = n;
        let mut out = vec![0.; volume(&d)?];
        if k == 0 || out.is_empty() {
            return Tensor::new(d, out);
        }
        for batch in 0..volume(&d[..axis])? {
            let left = a.offset(batch * m * k);
            let right = b.offset(batch * k * n);
            if fast && a.strides[axis..] == [k, 1] && b.strides[axis..] == [n, 1] {
                let lhs = &a.data[left..left + m * k];
                let rhs = &b.data[right..right + k * n];
                let block = &mut out[batch * m * n..(batch + 1) * m * n];
                for (row, dst) in lhs.chunks_exact(k).zip(block.chunks_exact_mut(n)) {
                    for (&x, src) in row.iter().zip(rhs.chunks_exact(n)) {
                        for (v, &y) in dst.iter_mut().zip(src) {
                            *v += x * y;
                        }
                    }
                }
                if block.iter().any(|v| !v.is_finite()) {
                    return Err("non-finite matrix product".into());
                }
                continue;
            }
            for i in 0..m {
                let row = left + i * a.strides[axis];
                let start = (batch * m + i) * n;
                let dst = &mut out[start..start + n];
                if fast && b.strides[axis + 1] == 1 {
                    // Independent columns, sequential terms. Infinity or NaN
                    // cannot become finite again through further additions.
                    for t in 0..k {
                        let x = a.data[row + t * a.strides[axis + 1]];
                        let base = right + t * b.strides[axis];
                        for (v, &y) in dst.iter_mut().zip(&b.data[base..base + n]) {
                            *v += x * y;
                        }
                    }
                    if dst.iter().any(|v| !v.is_finite()) {
                        return Err("non-finite matrix product".into());
                    }
                } else {
                    for (j, v) in dst.iter_mut().enumerate() {
                        for t in 0..k {
                            let x = a.data[row + t * a.strides[axis + 1]];
                            let y = b.data[right + t * b.strides[axis] + j * b.strides[axis + 1]];
                            *v = finite(*v + x * y).ok_or("non-finite matrix product")?;
                        }
                    }
                }
            }
        }
        Tensor::new(d, out)
    }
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
impl<T: Element> Tensor<T> {
    fn new(shape: Vec<usize>, data: Vec<T>) -> ResultOf<Self> {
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
        xs: &[T],
        start: &mut usize,
        d: &[&str],
        env: &Bindings,
        range: Option<(i64, i64)>,
    ) -> ResultOf<Self> {
        let shape = resolve(d, env)?;
        let end = *start + volume(&shape)?;
        let slice = xs.get(*start..end).ok_or("missing array data")?;
        T::validate(slice, range)?;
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
    fn values(&self) -> impl Iterator<Item = T> + '_ {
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
    #[allow(dead_code)] // Called by generated code.
    fn reshape_named(&self, axes: &[&str], env: &Bindings) -> ResultOf<Self> {
        self.reshape(self.reshape_dimensions(axes, env)?)
    }
    fn reshape_dimensions(&self, axes: &[&str], env: &Bindings) -> ResultOf<Vec<usize>> {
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
        Ok(d)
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
    fn length(&self) -> ResultOf<Self> {
        // The element limit keeps all vector lengths exact even in F32.
        Self::new(vec![], vec![T::from_length(self.shape[0])])
    }

    #[allow(dead_code)] // Called by generated code.
    fn unary(&self, op: &str) -> ResultOf<Self> {
        self.unary_checked(op).map_err(|e| e.to_string())
    }

    fn unary_checked(&self, op: &str) -> Result<Self, TensorFailure> {
        self.unary_into(op, Vec::with_capacity(self.data.len()))
    }
    fn unary_into(&self, op: &str, mut data: Vec<T>) -> Result<Self, TensorFailure> {
        let vals = self.values().map(|v| match op {
            "exp" => finite(v.real().exp()).map(T::from_real),
            "sqrt" => v.root(),
            "abs" => v.checked_abs(),
            "sign" => Some(v.signum()),
            _ => unreachable!(),
        });
        for v in vals {
            data.push(v.ok_or_else(|| {
                TensorFailure::Arithmetic(format!("{op} overflow or invalid argument"))
            })?);
        }
        Ok(Self::new(self.shape.clone(), data)?)
    }
    fn binary(&self, r: &Self, op: &str) -> ResultOf<Self> {
        self.binary_checked(r, op).map_err(|e| e.to_string())
    }

    fn binary_checked(&self, r: &Self, op: &str) -> Result<Self, TensorFailure> {
        let (d, views) = self.broadcast_views(r)?;
        let n = volume_checked(&d)?;
        Self::binary_into(d, views, op, Vec::with_capacity(n))
    }
    fn broadcast_views(&self, r: &Self) -> Result<(Vec<usize>, [Self; 2]), TensorFailure> {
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
                    return Err(TensorFailure::Bounds("broadcast mismatch"));
                }
                d[i] = k;
                steps[i] = v.strides[j];
            }
            v.strides = steps;
        }
        Ok((d, views))
    }
    fn binary_into(
        d: Vec<usize>,
        mut views: [Self; 2],
        op: &str,
        mut data: Vec<T>,
    ) -> Result<Self, TensorFailure> {
        let n = volume_checked(&d)?;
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
                "/" => a.divide(b),
                _ => unreachable!(),
            }
        });
        for v in vals {
            data.push(v.ok_or_else(|| {
                TensorFailure::Arithmetic("elementwise overflow or division by zero".into())
            })?);
        }
        Ok(Self::new(d, data)?)
    }
    #[allow(dead_code)] // Called by generated code.
    fn sum(&self) -> ResultOf<Self> {
        self.sum_checked().map_err(|e| e.to_string())
    }

    fn sum_checked(&self) -> Result<Self, TensorFailure> {
        let s = self
            .values()
            .try_fold(T::default(), T::checked_add)
            .ok_or_else(|| TensorFailure::Arithmetic("sum overflow".into()))?;
        Ok(Self::new(vec![], vec![s])?)
    }
    fn reduce(&self, axis: usize, fast: bool) -> ResultOf<Self> {
        let mut d = self.shape.clone();
        let k = d.remove(axis);
        let mut steps = self.strides.clone();
        let stride = steps.remove(axis);
        let n = volume(&d)?;
        let mut out = vec![T::default(); n];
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
    // Center around the first element so constant rows normalize to exact
    // zero. Reject overflowing row statistics even if their inverse is zero.
    fn layer32(&self, row: usize) -> ResultOf<(Vec<f32>, f32)> {
        let width = self.shape[1];
        let first = self.data[self.offset(row * width)].real() as f32;
        let mut values = (0..width)
            .map(|j| self.data[self.offset(row * width + j)].real() as f32 - first)
            .collect::<Vec<_>>();
        let mean = values.iter().sum::<f32>() / width as f32;
        let mut sum = 0f32;
        for x in &mut values {
            *x -= mean;
            sum += *x * *x;
        }
        let variance = finite32(sum).ok_or("non-finite layerNorm statistics")? / width as f32;
        let inv = 1.0 / (variance + 1e-5).sqrt();
        for x in &mut values {
            *x *= inv;
        }
        Ok((values, inv))
    }
    fn normalize(&self, axis: usize, layer: bool) -> ResultOf<Self> {
        let width = self.shape[axis];
        if width == 0 {
            return Err("normalization needs a nonempty axis".into());
        }
        if T::NAME == "F32" {
            let mut data = Vec::with_capacity(self.data.len());
            for r in 0..self.shape[0] {
                let p = if layer {
                    self.layer32(r)?.0
                } else {
                    self.probabilities(r, width)?.0
                };
                data.extend(p.into_iter().map(|x| T::from_real(x as f64)));
            }
            return Self::new(self.shape.clone(), data);
        }
        let mut data = self.values().collect::<Vec<_>>();
        if !data.is_empty() {
            let inner = volume(&self.shape[axis + 1..])?;
            let mut row = vec![0.; width];
            for block in data.chunks_exact_mut(width * inner) {
                for j in 0..inner {
                    for (i, x) in row.iter_mut().enumerate() {
                        *x = block[i * inner + j].real();
                    }
                    if layer {
                        layer_norm(&mut row);
                    } else {
                        softmax(&mut row)
                    }
                    for (i, &x) in row.iter().enumerate() {
                        block[i * inner + j] = T::from_real(x);
                    }
                }
            }
        }
        Self::new(self.shape.clone(), data)
    }

    fn attention(&self, key: &Self, value: &Self, fast: bool) -> ResultOf<Self> {
        let a = self.shape.len() - 2;
        let (q, d, k, n) = (
            self.shape[a],
            self.shape[a + 1],
            key.shape[a],
            value.shape[a + 1],
        );
        if d == 0 || k == 0 {
            return Err("attention needs nonempty depth and keys".into());
        }
        let mut shape = self.shape.clone();
        shape[a + 1] = k;
        // Apply the same logical intermediate size check in both schedules.
        volume(&shape)?;
        shape[a + 1] = n;
        let scale = (d as f64).sqrt();
        if !fast {
            let scores = self.matmul(&key.swap(a, a + 1, false)?, false)?;
            let divisor = Self::new(vec![], vec![T::from_real(scale)])?;
            return scores
                .binary(&divisor, "/")?
                .normalize(a + 1, false)?
                .matmul(value, false);
        }
        let mut result = vec![T::default(); volume(&shape)?];
        if q == 0 || shape[..a].contains(&0) {
            return Self::new(shape, result);
        }
        let mut scores = vec![0.; k];
        for batch in 0..volume(&shape[..a])? {
            let qb = self.offset(batch * q * d);
            let kb = key.offset(batch * k * d);
            let vb = if n == 0 {
                0
            } else {
                value.offset(batch * k * n)
            };
            for i in 0..q {
                let start = qb + i * self.strides[a];
                for (j, s) in scores.iter_mut().enumerate() {
                    let base = kb + j * key.strides[a];
                    let mut dot = 0.;
                    if self.strides[a + 1] == 1 && key.strides[a + 1] == 1 {
                        for (&x, &y) in self.data[start..start + d]
                            .iter()
                            .zip(&key.data[base..base + d])
                        {
                            dot += x.real() * y.real();
                        }
                    } else {
                        for h in 0..d {
                            dot += self.data[start + h * self.strides[a + 1]].real()
                                * key.data[base + h * key.strides[a + 1]].real();
                        }
                    }
                    *s = finite(dot).ok_or("non-finite matrix product")? / scale;
                }
                softmax(&mut scores);
                if n == 0 {
                    continue;
                }
                let at = (batch * q + i) * n;
                let dst = &mut result[at..at + n];
                for (j, &p) in scores.iter().enumerate() {
                    let base = vb + j * value.strides[a];
                    if value.strides[a + 1] == 1 {
                        for (x, &y) in dst.iter_mut().zip(&value.data[base..base + n]) {
                            *x = T::from_real(x.real() + p * y.real());
                        }
                    } else {
                        for (h, x) in dst.iter_mut().enumerate() {
                            *x = T::from_real(
                                x.real() + p * value.data[base + h * value.strides[a + 1]].real(),
                            );
                        }
                    }
                }
                if dst.iter().any(|x| !x.real().is_finite()) {
                    return Err("non-finite matrix product".into());
                }
            }
        }
        Self::new(shape, result)
    }
    fn matmul(&self, r: &Self, fast: bool) -> ResultOf<Self> {
        T::product(self, r, fast)
    }
}

fn softmax(row: &mut [f64]) {
    let max = row.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut total = 0.;
    for x in row.iter_mut() {
        // A difference below -746 rounds to zero after exp, including
        // opposite finite extremes whose difference would overflow.
        *x = if *x < -746. && max >= 0. {
            0.
        } else {
            (*x - max).exp()
        };
        total += *x;
    }
    for x in row {
        *x /= total;
    }
}
// Return the reciprocal standard deviation for the reverse pass.
fn layer_norm(row: &mut [f64]) -> f64 {
    if row.iter().all(|x| *x == row[0]) {
        row.fill(0.);
        return 1. / 1e-5f64.sqrt();
    }
    // Remove a common offset before scaling nearly equal inputs. Subtract
    // only for same-sign rows so opposite extremes cannot overflow.
    let origin = row[0];
    if row
        .iter()
        .all(|x| x.is_sign_negative() == origin.is_sign_negative())
    {
        for x in row.iter_mut() {
            *x -= origin;
        }
    }
    // Work in units of the largest magnitude to keep squares finite.
    let scale = row.iter().fold(1f64, |s, x| s.max(x.abs()));
    let count = row.len() as f64;
    let mean = row.iter().map(|x| x / scale).sum::<f64>() / count;
    let mut sum = 0.;
    for x in row.iter_mut() {
        *x = *x / scale - mean;
        sum += *x * *x;
    }
    let denom = (sum / count).sqrt().hypot(1e-5f64.sqrt() / scale);
    for x in row {
        *x /= denom;
    }
    (1. / scale) / denom
}
// Output axes first, then reduced axes in first-occurrence order.
// Repeated labels share one coordinate, including diagonals.
fn layout<D: Clone + Eq>(
    labels: &[&str],
    shapes: &[&[D]],
    out: &str,
) -> ResultOf<(Vec<u8>, Vec<D>)> {
    let mut keys = out.as_bytes().to_vec();
    for (i, key) in keys.iter().enumerate() {
        if keys[..i].contains(key) || !labels.iter().any(|s| s.as_bytes().contains(key)) {
            return Err("einsum output labels must be unique and present in inputs".into());
        }
    }
    let mut dims = vec![None; keys.len()];
    for (s, d) in labels.iter().zip(shapes) {
        if s.len() != d.len() {
            return Err(format!("einsum labels {s} do not match rank {}", d.len()));
        }
        for (c, k) in s.bytes().zip(*d) {
            if let Some(i) = keys.iter().position(|&x| x == c) {
                if dims[i].as_ref().is_some_and(|v| v != k) {
                    return Err(format!("einsum dimension mismatch for {}", c as char));
                }
                dims[i] = Some(k.clone());
            } else {
                keys.push(c);
                dims.push(Some(k.clone()));
            }
        }
    }
    Ok((keys, dims.into_iter().flatten().collect()))
}
impl<T: Element> Tensor<T> {
    fn contract(&self, r: Option<&Self>, labels: &[&str], out: &str, fast: bool) -> ResultOf<Self> {
        let mut operands = vec![self];
        operands.extend(r);
        let shapes = operands
            .iter()
            .map(|x| x.shape.as_slice())
            .collect::<Vec<_>>();
        let (keys, d) = layout(labels, &shapes, out)?;
        let mut steps = vec![[0usize; 2]; keys.len()];
        for (j, (v, s)) in operands.iter().zip(labels).enumerate() {
            for (c, step) in s.bytes().zip(&v.strides) {
                steps[keys.iter().position(|&k| k == c).unwrap()][j] += step;
            }
        }
        let (shape, red) = d.split_at(out.len());
        let mut data = vec![T::default(); volume(shape)?];
        if data.is_empty() || red.contains(&0) {
            return Self::new(shape.to_vec(), data);
        }
        let terms = volume(red)?;
        let mut coord = vec![0; keys.len()];
        let mut pos = [0usize, 0];
        let dot = r.filter(|_| fast && red.len() == 1 && steps[out.len()] == [1, 1]);
        for acc in &mut data {
            if let Some(y) = dot {
                let lhs = &self.data[pos[0]..pos[0] + terms];
                let rhs = &y.data[pos[1]..pos[1] + terms];
                for (&a, &b) in lhs.iter().zip(rhs) {
                    *acc = acc
                        .checked_add(a.checked_mul(b).ok_or("einsum product overflow")?)
                        .ok_or("einsum sum overflow")?;
                }
                advance(&mut coord[..out.len()], shape, &steps, &mut pos);
                continue;
            }
            for _ in 0..terms {
                let x = self.data[pos[0]];
                let term = if let Some(y) = r {
                    x.checked_mul(y.data[pos[1]])
                        .ok_or("einsum product overflow")?
                } else {
                    x
                };
                *acc = if red.is_empty() {
                    term
                } else {
                    acc.checked_add(term).ok_or("einsum sum overflow")?
                };
                advance(&mut coord, &d, &steps, &mut pos);
            }
        }
        Self::new(shape.to_vec(), data)
    }
}
// Advance one mixed-radix index without building the outer product.
fn advance(coord: &mut [usize], d: &[usize], steps: &[[usize; 2]], pos: &mut [usize; 2]) {
    for i in (0..d.len()).rev() {
        coord[i] += 1;
        if coord[i] < d[i] {
            for (p, s) in pos.iter_mut().zip(steps[i]) {
                *p += s
            }
            break;
        }
        coord[i] = 0;
        for (p, s) in pos.iter_mut().zip(steps[i]) {
            *p -= (d[i] - 1) * s
        }
    }
}
impl Tensor<i64> {
    fn integer_product(&self, r: &Self, fast: bool) -> ResultOf<Self> {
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
impl<T: Element> fmt::Display for Tensor<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn show<T: Element>(
            v: &Tensor<T>,
            f: &mut fmt::Formatter<'_>,
            axis: usize,
            at: usize,
        ) -> fmt::Result {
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
