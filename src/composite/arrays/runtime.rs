// Shared with standalone builds. Offsets and allocation sizes are derived
// from checked extents, including the extent of a reduction on an empty axis.
use array_view::{ArrayView, ViewError, element_count};
use std::{collections::BTreeMap, fmt};
type Bindings = BTreeMap<String, usize>;
type ResultOf<T> = Result<T, String>;
type TensorResult<T> = Result<T, TensorFailure>;

fn guard_extents(left: usize, right: usize, detail: &str) -> TensorResult<()> {
    if left != right {
        return Err(TensorFailure::bounds(format!(
            "{detail}: {left} conflicts with {right}"
        )));
    }
    Ok(())
}

#[derive(Debug)]
enum TensorFailure {
    Overflow,
    Limit(usize),
    Arithmetic(String),
    ArithmeticAt {
        reason: &'static str,
        index: usize,
    },
    /// The first result that does not fit, as [`place`] names it.
    ArithmeticIn {
        reason: &'static str,
        place: String,
    },
    Bounds(String),
    Precondition(String),
    InputCount {
        observed: usize,
        expected: usize,
    },
    /// A number needs more bits than it can have here.
    Large(&'static str),
    LargeAt {
        message: &'static str,
        index: usize,
    },
    LargeIn {
        message: &'static str,
        place: String,
    },
    View(ViewError),
}

/// The name of cell `number` of a result: its index along each axis.
fn place(number: usize, shape: &[usize]) -> String {
    if shape.len() < 2 {
        return number.to_string();
    }
    let mut rest = number;
    let mut indices: Vec<_> = (shape.iter().rev())
        .map(|extent| {
            let index = rest % extent;
            rest /= extent;
            index.to_string()
        })
        .collect();
    indices.reverse();
    format!("[{}]", indices.join(", "))
}

impl fmt::Display for TensorFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow => f.write_str("array element count overflow"),
            Self::Limit(_) => f.write_str("array exceeds element limit"),
            Self::Arithmetic(message) | Self::Bounds(message) | Self::Precondition(message) => {
                f.write_str(message)
            }
            Self::ArithmeticAt { reason, index } => {
                write!(f, "{reason} at logical index {index}")
            }
            Self::ArithmeticIn { reason, place } => write!(f, "{reason} in result {place}"),
            Self::Large(message) => f.write_str(message),
            Self::LargeAt { message, index } => {
                write!(f, "{message} at logical index {index}")
            }
            Self::LargeIn { message, place } => write!(f, "{message} in result {place}"),
            Self::InputCount { observed, expected } => {
                write!(f, "expected {expected} elements, got {observed}")
            }
            Self::View(error) => error.fmt(f),
        }
    }
}

impl From<TensorFailure> for String {
    fn from(failure: TensorFailure) -> Self {
        failure.to_string()
    }
}

impl From<ViewError> for TensorFailure {
    fn from(error: ViewError) -> Self {
        match error {
            ViewError::ElementLimit(n) => Self::Limit(n),
            _ => Self::View(error),
        }
    }
}

impl TensorFailure {
    /// The failure of a program on Ints, whose arithmetic only stops at the
    /// size of a number.
    #[allow(dead_code)] // Stock builds call it if the elements are Ints.
    fn limited(self, message: Option<&'static str>) -> Self {
        match (self, message) {
            (Self::Arithmetic(_), Some(message)) => Self::Large(message),
            (Self::ArithmeticAt { index, .. }, Some(message)) => Self::LargeAt { message, index },
            (Self::ArithmeticIn { place, .. }, Some(message)) => Self::LargeIn { message, place },
            (failure, _) => failure,
        }
    }

    fn arithmetic(message: impl Into<String>) -> Self {
        Self::Arithmetic(message.into())
    }

    fn bounds(message: impl Into<String>) -> Self {
        Self::Bounds(message.into())
    }

    fn precondition(message: impl Into<String>) -> Self {
        Self::Precondition(message.into())
    }
}

fn volume_checked(d: &[usize]) -> Result<usize, TensorFailure> {
    element_count(d).map_err(|error| match error {
        ViewError::Overflow => TensorFailure::Overflow,
        ViewError::ElementLimit(n) => TensorFailure::Limit(n),
        _ => unreachable!("element count only checks overflow and limits"),
    })
}

fn volume(d: &[usize]) -> ResultOf<usize> {
    volume_checked(d).map_err(|failure| failure.to_string())
}

fn broadcast_layout(
    operands: [(&[usize], &[usize]); 2],
) -> TensorResult<(Vec<usize>, [Vec<usize>; 2])> {
    let rank = operands[0].0.len().max(operands[1].0.len());
    let mut shape = vec![1; rank];
    let mut strides = [vec![0; rank], vec![0; rank]];
    for ((axes, source_strides), steps) in operands.into_iter().zip(&mut strides) {
        let pad = rank - axes.len();
        for (j, &extent) in axes.iter().enumerate() {
            if extent == 1 {
                continue;
            }
            let i = j + pad;
            if shape[i] != 1 && shape[i] != extent {
                return Err(TensorFailure::bounds(format!(
                    "broadcast mismatch at trailing axis {}: {} and {extent} are unequal and neither is 1",
                    rank - i,
                    shape[i]
                )));
            }
            shape[i] = extent;
            steps[i] = source_strides[j];
        }
    }
    volume_checked(&shape)?;
    Ok((shape, strides))
}

fn resolve(axes: &[&str], env: &Bindings) -> TensorResult<Vec<usize>> {
    axes
        .iter()
        .map(|axis| {
            if let Some(value) = env.get(*axis) {
                return Ok(*value);
            }
            let extent = |factor: &str| {
                factor
                    .parse()
                    .ok()
                    .or_else(|| env.get(factor).copied())
                    .ok_or_else(|| TensorFailure::precondition(format!("unbound dimension {factor}")))
            };
            if axis.contains('*') {
                let factors = axis.split('*').map(extent).collect::<TensorResult<Vec<_>>>()?;
                volume_checked(&factors)
            } else {
                extent(axis)
            }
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
    let lengths =
        vector_input::named_lengths(inputs, bindings).map_err(TensorFailure::precondition)?;
    vector_input::bind_lengths(inputs, count, lengths, volume_checked)
}

impl From<vector_input::LengthError> for TensorFailure {
    fn from(error: vector_input::LengthError) -> Self {
        match error {
            vector_input::LengthError::Message(message) => Self::Precondition(message),
            vector_input::LengthError::Count { observed, expected } => {
                Self::InputCount { observed, expected }
            }
        }
    }
}

#[derive(Clone)]
struct Tensor<T>(ArrayView<T>);

impl<T> std::ops::Deref for Tensor<T> {
    type Target = ArrayView<T>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

trait Element: Clone + Default + fmt::Display {
    /// What to report instead of an overflow, if only the size of a number can
    /// stop its arithmetic.
    const TOO_LARGE: Option<&'static str> = None;
    // Only reachable after the planner checks for an F64 signature.
    fn from_real(_: f64) -> Self {
        unreachable!("F64 operation on integer array")
    }
    fn from_int(_: i64) -> Self {
        unreachable!("Int literal in a floating-point array")
    }
    fn real(&self) -> f64 {
        unreachable!("F64 operation on integer array")
    }
    const NAME: &'static str;
    fn from_length(n: usize) -> Self;
    fn validate(xs: &[Self], range: Option<(i64, i64)>) -> TensorResult<()> {
        Self::validate_values(xs.iter().cloned(), range)
    }
    fn validate_values(
        xs: impl Iterator<Item = Self>,
        range: Option<(i64, i64)>,
    ) -> TensorResult<()>;
    /// The sum where a step does not fit, if the result can fit all the same.
    fn exact_sum(_: impl Iterator<Item = Self>) -> Option<Self> {
        None
    }
    /// The sum of whole numbers, which fails only if it does not fit itself.
    fn whole_sum<I: Iterator<Item = Self>>(items: impl Fn() -> I) -> Option<Self> {
        let quick = items().try_fold(Self::default(), Self::checked_add);
        quick.or_else(|| Self::exact_sum(items()))
    }
    /// Whether a failed sum names no item.
    const WHOLE: bool = false;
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
    fn product(
        a: &Tensor<Self>,
        b: &Tensor<Self>,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Tensor<Self>>;
}
impl Element for i64 {
    const NAME: &'static str = "Int";
    const WHOLE: bool = true;
    fn exact_sum(items: impl Iterator<Item = Self>) -> Option<Self> {
        totals::sum(items)
    }
    fn from_int(n: i64) -> Self {
        n
    }
    fn from_length(n: usize) -> Self {
        n as i64
    }
    fn validate_values(
        mut xs: impl Iterator<Item = Self>,
        range: Option<(i64, i64)>,
    ) -> TensorResult<()> {
        if let Some((l, h)) = range
            && xs.any(|x| !(l..=h).contains(&x))
        {
            return Err(TensorFailure::precondition(format!(
                "input outside [{l}, {h}]"
            )));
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
    fn product(
        a: &Tensor<Self>,
        b: &Tensor<Self>,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Tensor<Self>> {
        a.integer_product(b, fast, path)
    }
}
fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}
fn finite32(x: f32) -> Option<f32> {
    x.is_finite().then_some(x)
}
impl<T: Element> Tensor<T> {
    fn map_leading<E>(
        &self,
        empty_axes: Option<Vec<usize>>,
        mut apply: impl FnMut(Self) -> Result<Self, E>,
        fail: impl Fn(TensorFailure) -> E,
        path: &mut impl SelectPath,
    ) -> Result<Self, E> {
        let count = self.shape[0];
        let cell = &self.shape[1..];
        if count == 0 {
            path.select(ArrayPath::Empty, None);
            let mut shape = vec![0];
            shape.extend(empty_axes.ok_or_else(|| {
                fail(TensorFailure::bounds("cannot infer result axes of an empty map"))
            })?);
            return Self::new(shape, vec![]).map_err(fail);
        }
        if count == 1 {
            path.boundary(ArrayBoundary::Singleton);
        }
        let width = volume_checked(cell).map_err(&fail)?;
        path.select(ArrayPath::Direct, None);
        let mut shape = vec![count];
        let mut data = Vec::new();
        for index in 0..count {
            let offset = if width == 0 {
                self.base_offset()
            } else {
                self.offset(index * width)
            };
            let input = ArrayView::from_owner(
                self.data.clone(),
                offset,
                self.strides[1..].to_vec(),
                cell.to_vec(),
            )
            .map(Self)
            .map_err(|error| fail(error.into()))?;
            let result = apply(input)?;
            if index == 0 {
                shape.extend_from_slice(&result.shape);
                data.reserve_exact(volume_checked(&shape).map_err(&fail)?);
            } else if result.shape != shape[1..] {
                return Err(fail(TensorFailure::bounds("mapped results have different shapes")));
            }
            data.extend(result.values());
        }
        Self::new(shape, data).map_err(fail)
    }

    fn probabilities(&self, row: usize, len: usize) -> TensorResult<Vec<f32>> {
        let start = row * self.shape.last().unwrap();
        let mut p = (0..len)
            .map(|j| self.data[self.offset(start + j)].real() as f32)
            .collect::<Vec<_>>();
        let max = p
            .iter()
            .copied()
            .reduce(f32::max)
            .ok_or_else(|| TensorFailure::bounds("empty class axis"))?;
        let mut total = 0f32;
        for x in &mut p {
            *x = (*x - max).exp();
            total += *x;
        }
        for x in &mut p {
            *x /= total;
        }
        Ok(p)
    }
    /// Normalize row `r` of each square matrix over its first `r + 1` cells.
    fn causal_softmax(&self) -> TensorResult<Self> {
        let (dims, last) = self.shape.split_at(self.shape.len() - 1);
        let (rows, width) = (volume_checked(dims)?, last[0]);
        let mut data = vec![T::default(); volume_checked(&self.shape)?];
        for r in 0..rows {
            for (j, x) in self
                .probabilities(r, r % width + 1)?
                .into_iter()
                .enumerate()
            {
                data[r * width + j] = T::from_real(x as f64)
            }
        }
        Self::new(self.shape.clone(), data)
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
    fn real(&self) -> f64 {
        *self as f64
    }
    fn validate_values(
        mut xs: impl Iterator<Item = Self>,
        _: Option<(i64, i64)>,
    ) -> TensorResult<()> {
        if xs.all(Self::is_finite) {
            Ok(())
        } else {
            Err(TensorFailure::precondition("non-finite F32 input"))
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
    fn product(
        a: &Tensor<Self>,
        b: &Tensor<Self>,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Tensor<Self>> {
        let h = a.shape.len() - 2;
        let (m, k, n) = (a.shape[h], a.shape[h + 1], b.shape[h + 1]);
        let mut shape = a.shape.clone();
        shape[h + 1] = n;
        let mut data = vec![0.; volume_checked(&shape)?];
        if k == 1 && !data.is_empty() {
            path.boundary(ArrayBoundary::Singleton);
        }
        path.select(
            if k == 0 || data.is_empty() {
                ArrayPath::Empty
            } else {
                ArrayPath::CheckedProduct
            },
            (fast && k != 0 && !data.is_empty()).then_some(ArrayFallback::UnsupportedPrecision),
        );
        if k > 0 {
            for (p, x) in data.iter_mut().enumerate() {
                let batch = p / (m * n);
                let left = a.offset(p / n * k);
                let right = b.offset(batch * k * n + p % n);
                for j in 0..k {
                    *x += a.data[left + j * a.strides[h + 1]] * b.data[right + j * b.strides[h]];
                }
                if !x.is_finite() {
                    return Err(TensorFailure::arithmetic("non-finite matrix product"));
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
    fn real(&self) -> f64 {
        *self
    }
    const NAME: &'static str = "F64";
    fn from_length(n: usize) -> Self {
        n as f64
    }
    fn validate_values(
        mut xs: impl Iterator<Item = Self>,
        _: Option<(i64, i64)>,
    ) -> TensorResult<()> {
        if xs.all(Self::is_finite) {
            Ok(())
        } else {
            Err(TensorFailure::precondition("non-finite F64 input"))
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
    fn product(
        a: &Tensor<Self>,
        b: &Tensor<Self>,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Tensor<Self>> {
        let axis = a.shape.len() - 2;
        let (m, k, n) = (a.shape[axis], a.shape[axis + 1], b.shape[axis + 1]);
        let mut d = a.shape.clone();
        d[axis + 1] = n;
        let mut out = vec![0.; volume_checked(&d)?];
        if k == 0 || out.is_empty() {
            path.select(ArrayPath::Empty, None);
            return Tensor::new(d, out);
        }
        if k == 1 {
            path.boundary(ArrayBoundary::Singleton);
        }
        for batch in 0..volume_checked(&d[..axis])? {
            let left = a.offset(batch * m * k);
            let right = b.offset(batch * k * n);
            if fast && a.strides[axis..] == [k, 1] && b.strides[axis..] == [n, 1] {
                path.select(ArrayPath::DenseProduct, None);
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
                    return Err(TensorFailure::arithmetic("non-finite matrix product"));
                }
                continue;
            }
            for i in 0..m {
                let row = left + i * a.strides[axis];
                let start = (batch * m + i) * n;
                let dst = &mut out[start..start + n];
                if fast && b.strides[axis + 1] == 1 {
                    path.select(ArrayPath::ColumnProduct, Some(ArrayFallback::Layout));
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
                        return Err(TensorFailure::arithmetic("non-finite matrix product"));
                    }
                } else {
                    path.select(
                        ArrayPath::CheckedProduct,
                        Some(if fast {
                            ArrayFallback::Layout
                        } else {
                            ArrayFallback::Reference
                        }),
                    );
                    for (j, v) in dst.iter_mut().enumerate() {
                        for t in 0..k {
                            let x = a.data[row + t * a.strides[axis + 1]];
                            let y = b.data[right + t * b.strides[axis] + j * b.strides[axis + 1]];
                            *v = finite(*v + x * y).ok_or_else(|| {
                                TensorFailure::arithmetic("non-finite matrix product")
                            })?;
                        }
                    }
                }
            }
        }
        Tensor::new(d, out)
    }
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
fn dense_product(
    a: &[i64],
    b: &[i64],
    dst: &mut [i64],
    k: usize,
    n: usize,
    _narrow: bool,
    path: &mut impl SelectPath,
) {
    let tiled = n.is_multiple_of(16) && a.len().is_multiple_of(4 * k);
    if !tiled {
        path.boundary(ArrayBoundary::Unaligned);
    }
    #[cfg(target_arch = "x86_64")]
    if _narrow && tiled && is_x86_feature_detected!("avx512f") {
        path.select(ArrayPath::Avx512Product, None);
        return unsafe { tile_product(a, b, dst, k, n) };
    }
    path.select(
        ArrayPath::DenseProduct,
        Some(ArrayFallback::SimdRequirements),
    );
    for (lhs, out) in a.chunks_exact(k).zip(dst.chunks_exact_mut(n)) {
        for (&x, right) in lhs.iter().zip(b.chunks_exact(n)) {
            for (v, &y) in out.iter_mut().zip(right) {
                *v = v.wrapping_add(x.wrapping_mul(y));
            }
        }
    }
}
impl<T: Element> Tensor<T> {
    fn new(shape: Vec<usize>, data: Vec<T>) -> TensorResult<Self> {
        if volume_checked(&shape)? != data.len() {
            return Err(TensorFailure::bounds(format!(
                "shape {shape:?} incompatible with {} elements",
                data.len()
            )));
        }
        ArrayView::from_vec(shape, data)
            .map(Self)
            .map_err(Into::into)
    }
    fn input(
        xs: &[T],
        start: &mut usize,
        d: &[&str],
        env: &Bindings,
        range: Option<(i64, i64)>,
    ) -> TensorResult<Self> {
        let shape = resolve(d, env)?;
        let end = *start + volume_checked(&shape)?;
        let slice = xs
            .get(*start..end)
            .ok_or_else(|| TensorFailure::precondition("missing array data"))?;
        T::validate(slice, range)?;
        *start = end;
        Self::new(shape, slice.to_vec())
    }
    fn values(&self) -> impl Iterator<Item = T> + '_ {
        self.iter().cloned()
    }
    fn reshape(&self, shape: Vec<usize>) -> TensorResult<Self> {
        Ok(Self(self.0.reshape(shape)?))
    }
    fn slice(&self, axis: usize, start: usize, end: usize) -> TensorResult<Self> {
        Ok(Self(self.0.slice(axis, start..end)?))
    }
    fn slice_path(
        &self,
        axis: usize,
        start: usize,
        end: usize,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
        let result = self.slice(axis, start, end);
        path.select(
            if result.is_ok() {
                ArrayPath::View
            } else {
                ArrayPath::GuardRejected(ArrayGuard::ValidSliceRange)
            },
            None,
        );
        result
    }
    fn compact(&self) -> TensorResult<Self> {
        Ok(Self(self.0.compact()?))
    }
    fn compact_path(&self, path: &mut impl SelectPath) -> TensorResult<Self> {
        path.select(ArrayPath::Materialized, None);
        self.compact()
    }
    #[allow(dead_code)] // Called by generated code.
    fn reshape_named(&self, axes: &[&str], env: &Bindings) -> TensorResult<Self> {
        self.reshape(self.reshape_dimensions(axes, env)?)
    }
    fn reshape_dimensions(&self, axes: &[&str], env: &Bindings) -> TensorResult<Vec<usize>> {
        let mut d = resolve(
            &axes
                .iter()
                .map(|&s| if s == "_" { "1" } else { s })
                .collect::<Vec<_>>(),
            env,
        )?;
        if let Some(i) = axes.iter().position(|&s| s == "_") {
            let divisor = volume_checked(&d)?;
            if divisor == 0 {
                return Err(TensorFailure::bounds(
                    "ambiguous reshape with zero divisor: cannot infer reshape dimension",
                ));
            }
            if !self.len().is_multiple_of(divisor) {
                return Err(TensorFailure::bounds(
                    "cannot infer reshape dimension: requires exact divisibility",
                ));
            }
            d[i] = self.len() / divisor;
        }
        Ok(d)
    }
    fn swap(&self, a: usize, b: usize, fast: bool) -> TensorResult<Self> {
        self.swap_path(a, b, fast, &mut ())
    }
    fn swap_path(
        &self,
        a: usize,
        b: usize,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
        let out = self.swap_axes(a, b)?;
        if fast {
            path.select(ArrayPath::View, None);
            Ok(Self(out))
        } else {
            path.select(ArrayPath::Materialized, Some(ArrayFallback::Reference));
            Ok(Self(out.compact()?))
        }
    }
    fn length(&self) -> TensorResult<Self> {
        // The element limit keeps all vector lengths exact even in F32.
        Self::new(vec![], vec![T::from_length(self.shape[0])])
    }

    fn unary_checked(&self, op: &str) -> Result<Self, TensorFailure> {
        self.unary_into(op, Vec::with_capacity(self.len()))
    }
    fn unary_element(v: T, op: &str, index: usize) -> TensorResult<T> {
        let (value, reason) = match op {
            "exp" => (
                finite(v.real().exp()).map(T::from_real),
                "exp overflow or invalid argument",
            ),
            "sqrt" => (v.root(), "sqrt overflow or invalid argument"),
            "abs" => (v.checked_abs(), "abs overflow or invalid argument"),
            "sign" => return Ok(v.signum()),
            _ => unreachable!(),
        };
        value.ok_or(TensorFailure::ArithmeticAt { reason, index })
    }

    fn unary_into(&self, op: &str, mut data: Vec<T>) -> Result<Self, TensorFailure> {
        for (index, v) in self.values().enumerate() {
            data.push(Self::unary_element(v, op, index)?);
        }
        Self::new(self.shape.clone(), data)
    }

    fn binary_checked(&self, r: &Self, op: &str) -> Result<Self, TensorFailure> {
        let (d, views) = self.broadcast_views(r)?;
        let n = views[0].len();
        Self::binary_into(d, views, op, Vec::with_capacity(n))
    }
    fn broadcast_views(&self, r: &Self) -> Result<(Vec<usize>, [Self; 2]), TensorFailure> {
        let (d, [left, right]) =
            broadcast_layout([(&self.shape, &self.strides), (&r.shape, &r.strides)])?;
        let make = |v: &Self, steps| {
            ArrayView::from_owner(v.data.clone(), v.base_offset(), steps, d.clone())
                .map(Self)
                .map_err(TensorFailure::from)
        };
        let views = [make(self, left)?, make(r, right)?];
        Ok((d, views))
    }
    fn binary_into(
        d: Vec<usize>,
        views: [Self; 2],
        op: &str,
        mut data: Vec<T>,
    ) -> Result<Self, TensorFailure> {
        let vals = views[0].values().zip(views[1].values()).map(|(a, b)| match op {
            "+" => a.checked_add(b),
            "-" => a.checked_sub(b),
            "*" => a.checked_mul(b),
            "/" => a.divide(b),
            _ => unreachable!(),
        });
        for (index, v) in vals.enumerate() {
            data.push(v.ok_or(TensorFailure::ArithmeticAt {
                reason: "elementwise overflow or division by zero",
                index,
            })?);
        }
        Self::new(d, data)
    }

    fn sum_checked(&self) -> Result<Self, TensorFailure> {
        let s = self
            .values()
            .enumerate()
            .try_fold(T::default(), |accumulator, (index, value)| {
                accumulator.checked_add(value).ok_or(index)
            })
            .or_else(|index| T::exact_sum(self.values()).ok_or(index))
            .map_err(|index| match T::WHOLE {
                true => TensorFailure::arithmetic("sum overflow"),
                false => TensorFailure::ArithmeticAt {
                    reason: "sum overflow",
                    index,
                },
            })?;
        Self::new(vec![], vec![s])
    }
    fn sum_checked_path(&self, path: &mut impl SelectPath) -> Result<Self, TensorFailure> {
        if self.len() == 1 {
            path.boundary(ArrayBoundary::Singleton);
        }
        path.select(
            if self.is_empty() {
                ArrayPath::Empty
            } else {
                ArrayPath::Direct
            },
            None,
        );
        self.sum_checked()
    }
    fn reduce_path(
        &self,
        axis: usize,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
        let mut d = self.shape.clone();
        let k = d.remove(axis);
        let mut steps = self.strides.clone();
        let stride = steps.remove(axis);
        let n = volume_checked(&d)?;
        let mut out = vec![T::default(); n];
        if k == 0 || n == 0 {
            path.select(ArrayPath::Empty, None);
            return Self::new(d, out);
        }
        if k == 1 {
            path.boundary(ArrayBoundary::Singleton);
        }
        let inner = volume_checked(&self.shape[axis + 1..])?;
        if fast && let Some(data) = self.as_slice() {
            path.select(ArrayPath::DenseReduction, None);
            let complete = 'dense: {
                for (block, acc) in data.chunks_exact(k * inner).zip(out.chunks_exact_mut(inner)) {
                    for row in block.chunks_exact(inner) {
                        for (v, x) in acc.iter_mut().zip(row) {
                            let Some(next) = v.clone().checked_add(x.clone()) else {
                                break 'dense false;
                            };
                            *v = next;
                        }
                    }
                }
                true
            };
            if complete {
                return Self::new(d, out);
            }
            // Interleaved lanes can find an overflow in a later output cell
            // first. Replay the pure reduction in output order to locate it.
            path.select(ArrayPath::StridedReduction, Some(ArrayFallback::CheckedReplay));
            out.fill(T::default());
        } else {
            path.select(
                ArrayPath::StridedReduction,
                Some(if fast {
                    ArrayFallback::Layout
                } else {
                    ArrayFallback::Reference
                }),
            );
        }
        let view = ArrayView::from_owner(self.data.clone(), self.base_offset(), steps, d.clone())?;
        if T::WHOLE {
            for (i, v) in out.iter_mut().enumerate() {
                let base = view.offset(i);
                let items = || (0..k).map(|j| self.data[base + j * stride].clone());
                let total = T::whole_sum(items);
                *v = total.ok_or_else(|| match d.as_slice() {
                    [] => TensorFailure::arithmetic("axis sum overflow"),
                    d => TensorFailure::ArithmeticIn {
                        reason: "axis sum overflow",
                        place: place(i, d),
                    },
                })?;
            }
            return Self::new(d, out);
        }
        for (i, v) in out.iter_mut().enumerate() {
            let base = view.offset(i);
            for j in 0..k {
                *v = (v.clone())
                    .checked_add(self.data[base + j * stride].clone())
                    .ok_or_else(|| TensorFailure::ArithmeticAt {
                        reason: "axis sum overflow",
                        index: (i / inner * k + j) * inner + i % inner,
                    })?;
            }
        }
        Self::new(d, out)
    }
    // Center around the first element so constant rows normalize to exact
    // zero. Reject overflowing row statistics even if their inverse is zero.
    fn layer32(&self, row: usize) -> TensorResult<Vec<f32>> {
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
        let variance = finite32(sum)
            .ok_or_else(|| TensorFailure::arithmetic("non-finite layerNorm statistics"))?
            / width as f32;
        let inv = 1.0 / (variance + 1e-5).sqrt();
        for x in &mut values {
            *x *= inv;
        }
        Ok(values)
    }
    fn normalize(&self, axis: usize, layer: bool) -> TensorResult<Self> {
        self.normalize_path(axis, layer, &mut ())
    }
    fn normalize_path(
        &self,
        axis: usize,
        layer: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
        let width = self.shape[axis];
        if width == 0 {
            path.select(
                ArrayPath::GuardRejected(ArrayGuard::NonemptyNormalizationAxis),
                None,
            );
            return Err(TensorFailure::bounds("normalization needs a nonempty axis"));
        }
        path.select(
            if self.is_empty() {
                ArrayPath::Empty
            } else {
                ArrayPath::Direct
            },
            None,
        );
        if T::NAME == "F32" {
            let mut data = Vec::with_capacity(self.len());
            for r in 0..self.shape[0] {
                let p = if layer {
                    self.layer32(r)?
                } else {
                    self.probabilities(r, width)?
                };
                data.extend(p.into_iter().map(|x| T::from_real(x as f64)));
            }
            return Self::new(self.shape.clone(), data);
        }
        let mut data = self.values().collect::<Vec<_>>();
        if !data.is_empty() {
            let inner = volume_checked(&self.shape[axis + 1..])?;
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

    fn attention_path(
        &self,
        key: &Self,
        value: &Self,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
        let a = self.shape.len() - 2;
        let (q, d, k, n) = (
            self.shape[a],
            self.shape[a + 1],
            key.shape[a],
            value.shape[a + 1],
        );
        if d == 0 || k == 0 {
            path.select(
                ArrayPath::GuardRejected(ArrayGuard::NonemptyAttentionDepthAndKeys),
                None,
            );
            return Err(TensorFailure::bounds(
                "attention needs nonempty depth and keys",
            ));
        }
        let mut shape = self.shape.clone();
        shape[a + 1] = k;
        // Apply the same logical intermediate size check in both schedules.
        volume_checked(&shape)?;
        shape[a + 1] = n;
        let result_len = volume_checked(&shape)?;
        let scale = (d as f64).sqrt();
        if !fast {
            path.select(
                if q == 0 || shape[..a].contains(&0) {
                    ArrayPath::Empty
                } else {
                    ArrayPath::SeparateAttention
                },
                Some(ArrayFallback::Reference),
            );
            let scores = self.matmul(&key.swap(a, a + 1, false)?, false)?;
            let divisor = Self::new(vec![], vec![T::from_real(scale)])?;
            return scores
                .binary_checked(&divisor, "/")?
                .normalize(a + 1, false)?
                .matmul(value, false);
        }
        let mut result = vec![T::default(); result_len];
        if q == 0 || shape[..a].contains(&0) {
            path.select(ArrayPath::Empty, None);
            return Self::new(shape, result);
        }
        path.select(ArrayPath::FusedAttention, None);
        let mut scores = vec![0.; k];
        for batch in 0..volume_checked(&shape[..a])? {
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
                        for (x, y) in self.data[start..start + d]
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
                    *s = finite(dot)
                        .ok_or_else(|| TensorFailure::arithmetic("non-finite matrix product"))?
                        / scale;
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
                        for (x, y) in dst.iter_mut().zip(&value.data[base..base + n]) {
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
                    return Err(TensorFailure::arithmetic("non-finite matrix product"));
                }
            }
        }
        Self::new(shape, result)
    }
    fn matmul(&self, r: &Self, fast: bool) -> TensorResult<Self> {
        self.matmul_path(r, fast, &mut ())
    }
    fn matmul_path(&self, r: &Self, fast: bool, path: &mut impl SelectPath) -> TensorResult<Self> {
        let rank = self.shape.len();
        if rank < 2
            || r.shape.len() != rank
            || self.shape[..rank - 2] != r.shape[..rank - 2]
            || self.shape[rank - 1] != r.shape[rank - 2]
        {
            path.select(
                ArrayPath::GuardRejected(ArrayGuard::CompatibleProductDimensions),
                None,
            );
            return Err(TensorFailure::bounds("matmul dimension mismatch"));
        }
        T::product(self, r, fast, path)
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
// Return the reciprocal standard deviation.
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
) -> TensorResult<(Vec<u8>, Vec<D>)> {
    let mut keys = out.as_bytes().to_vec();
    for (i, key) in keys.iter().enumerate() {
        if keys[..i].contains(key) || !labels.iter().any(|s| s.as_bytes().contains(key)) {
            return Err(TensorFailure::bounds(
                "einsum output labels must be unique and present in inputs",
            ));
        }
    }
    let mut dims = vec![None; keys.len()];
    for (s, d) in labels.iter().zip(shapes) {
        if s.len() != d.len() {
            return Err(TensorFailure::bounds(format!(
                "einsum labels {s} do not match rank {}",
                d.len()
            )));
        }
        for (c, k) in s.bytes().zip(*d) {
            if let Some(i) = keys.iter().position(|&x| x == c) {
                if dims[i].as_ref().is_some_and(|v| v != k) {
                    return Err(TensorFailure::bounds(format!(
                        "einsum dimension mismatch for {}",
                        c as char
                    )));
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
    fn contract_path(
        &self,
        r: Option<&Self>,
        labels: &[&str],
        out: &str,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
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
        let mut data = vec![T::default(); volume_checked(shape)?];
        if data.is_empty() || red.contains(&0) {
            path.select(ArrayPath::Empty, None);
            return Self::new(shape.to_vec(), data);
        }
        let terms = volume_checked(red)?;
        if !red.is_empty() && terms == 1 {
            path.boundary(ArrayBoundary::Singleton);
        }
        let mut coord = vec![0; keys.len()];
        let mut pos = [self.base_offset(), r.map_or(0, |v| v.base_offset())];
        let dot = r.filter(|_| fast && red.len() == 1 && steps[out.len()] == [1, 1]);
        if dot.is_some() {
            path.select(ArrayPath::ContiguousDot, None);
        } else {
            path.select(
                ArrayPath::GeneralContraction,
                Some(if fast {
                    ArrayFallback::Layout
                } else {
                    ArrayFallback::Reference
                }),
            );
        }
        for acc in &mut data {
            if let Some(y) = dot {
                let lhs = &self.data[pos[0]..pos[0] + terms];
                let rhs = &y.data[pos[1]..pos[1] + terms];
                for (a, b) in lhs.iter().zip(rhs) {
                    *acc = (acc.clone())
                        .checked_add(
                            a.clone().checked_mul(b.clone()).ok_or_else(|| {
                                TensorFailure::arithmetic("einsum product overflow")
                            })?,
                        )
                        .ok_or_else(|| TensorFailure::arithmetic("einsum sum overflow"))?;
                }
                advance(&mut coord[..out.len()], shape, &steps, &mut pos);
                continue;
            }
            let start = pos;
            for _ in 0..terms {
                let x = self.data[pos[0]].clone();
                let term = if let Some(y) = r {
                    x.checked_mul(y.data[pos[1]].clone())
                        .ok_or_else(|| TensorFailure::arithmetic("einsum product overflow"))?
                } else {
                    x
                };
                if red.is_empty() {
                    *acc = term;
                } else if let Some(sum) = acc.clone().checked_add(term) {
                    *acc = sum;
                } else if T::WHOLE && r.is_none() {
                    // Only the result has to fit. Add all its terms again.
                    let sum = self.exact_terms(start, red, &steps[out.len()..]);
                    *acc = sum.ok_or_else(|| TensorFailure::arithmetic("einsum sum overflow"))?;
                    coord[out.len()..].fill(0);
                    pos = start;
                    advance(&mut coord[..out.len()], shape, &steps, &mut pos);
                    break;
                } else {
                    return Err(TensorFailure::arithmetic("einsum sum overflow"));
                }
                advance(&mut coord, &d, &steps, &mut pos);
            }
        }
        Self::new(shape.to_vec(), data)
    }

    /// The exact sum of the terms of one result of `einsum`.
    #[cold]
    #[inline(never)]
    fn exact_terms(&self, mut pos: [usize; 2], d: &[usize], steps: &[[usize; 2]]) -> Option<T> {
        let mut coord = vec![0; d.len()];
        T::exact_sum((0..d.iter().product()).map(|_| {
            let x = self.data[pos[0]].clone();
            advance(&mut coord, d, steps, &mut pos);
            x
        }))
    }
}
// Advance one mixed-radix index without building the outer product.
#[inline]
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
    fn integer_product(
        &self,
        r: &Self,
        fast: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Self> {
        let a = self.shape.len() - 2;
        let (m, k, n) = (self.shape[a], self.shape[a + 1], r.shape[a + 1]);
        let mut d = self.shape.clone();
        d[a + 1] = n;
        let mut out = vec![0i64; volume_checked(&d)?];
        if out.is_empty() || k == 0 {
            path.select(ArrayPath::Empty, None);
            return Self::new(d, out);
        }
        if k == 1 {
            path.boundary(ArrayBoundary::Singleton);
        }
        let bound = |v: &Self| v.values().map(|x| x.unsigned_abs()).max().unwrap_or(0) as u128;
        let (lmax, rmax) = if fast {
            (bound(self), bound(r))
        } else {
            (0, 0)
        };
        let bounded =
            fast && lmax.saturating_mul(rmax).saturating_mul(k as u128) <= i64::MAX as u128;
        for batch in 0..volume_checked(&d[..a])? {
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
                    path,
                );
                continue;
            }
            for i in 0..m {
                let row = left + i * self.strides[a];
                let start = (batch * m + i) * n;
                let dst = &mut out[start..start + n];
                if bounded && r.strides[a + 1] == 1 {
                    path.select(ArrayPath::ColumnProduct, Some(ArrayFallback::Layout));
                    for t in 0..k {
                        let x = self.data[row + t * self.strides[a + 1]];
                        let base = right + t * r.strides[a];
                        for (v, &y) in dst.iter_mut().zip(&r.data[base..base + n]) {
                            *v = v.wrapping_add(x.wrapping_mul(y));
                        }
                    }
                } else {
                    path.select(
                        ArrayPath::CheckedProduct,
                        Some(if !fast {
                            ArrayFallback::Reference
                        } else if !bounded {
                            ArrayFallback::ArithmeticBound
                        } else {
                            ArrayFallback::Layout
                        }),
                    );
                    for (j, v) in dst.iter_mut().enumerate() {
                        for t in 0..k {
                            let x = self.data[row + t * self.strides[a + 1]];
                            let y = r.data[right + t * r.strides[a] + j * r.strides[a + 1]];
                            *v = v
                                .checked_add(x.checked_mul(y).ok_or_else(|| {
                                    TensorFailure::arithmetic("matmul product overflow")
                                })?)
                                .ok_or_else(|| TensorFailure::arithmetic("matmul sum overflow"))?;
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
        if self.is_empty() {
            return f.write_str("[]");
        }
        show(self, f, 0, self.base_offset())
    }
}
