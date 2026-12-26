//! Ints beyond 64 bits in the array evaluator (bn-1rkna). A program on Ints runs
//! on words. If that stops in arithmetic, the same program runs again on numbers
//! of any size: it is pure, so the second run finds the exact result, or the
//! first failure that has another cause. A program whose values fit pays nothing.
use super::{ArrayFallback, ArrayPath, volume_checked};
use super::{Element, Plan, SelectPath, Tensor, TensorFailure, TensorResult};
use crate::integer::{Integer, TOO_LARGE};
use crate::{ExecutionFailure, FailureClass};

pub(super) fn whole(xs: &[i64]) -> Vec<Integer> {
    xs.iter().map(|&x| x.into()).collect()
}

impl Plan {
    /// The result on words, or of `exact` if a number did not fit in one. An
    /// I64 has no larger form.
    pub(super) fn or_exact<T>(
        &self,
        words: Result<T, ExecutionFailure>,
        exact: impl FnOnce() -> Result<T, ExecutionFailure>,
    ) -> Result<T, ExecutionFailure> {
        let ints = !self.inputs[0].real && !self.inputs[0].sized;
        match words {
            Err(failure) if ints && failure.class == FailureClass::Arithmetic => exact(),
            words => words,
        }
    }
}

impl Default for Integer {
    fn default() -> Self {
        0.into()
    }
}

/// See `large::Large`: a number beyond 64 bits has no JSON yet.
impl serde::Serialize for Integer {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.word_or_error() {
            Ok(word) => serializer.serialize_i64(word),
            Err(_) => Err(serde::ser::Error::custom(crate::large::JSON)),
        }
    }
}

impl Element for Integer {
    const TOO_LARGE: Option<&'static str> = Some(TOO_LARGE);
    const NAME: &'static str = "Int";
    fn from_int(n: i64) -> Self {
        n.into()
    }
    fn from_length(n: usize) -> Self {
        (n as i64).into()
    }
    fn validate_values(
        xs: impl Iterator<Item = Self>,
        range: Option<(i64, i64)>,
    ) -> TensorResult<()> {
        let Some((low, high)) = range else {
            return Ok(());
        };
        let inside = |x: Self| x.word_or_error().is_ok_and(|x| (low..=high).contains(&x));
        if xs.map(inside).all(|inside| inside) {
            return Ok(());
        }
        Err(TensorFailure::precondition(format!(
            "input outside [{low}, {high}]"
        )))
    }
    fn same_value(self, other: Self) -> bool {
        self == other
    }
    fn checked_add(self, b: Self) -> Option<Self> {
        self.plus(&b).ok()
    }
    fn checked_sub(self, b: Self) -> Option<Self> {
        self.minus(&b).ok()
    }
    fn checked_mul(self, b: Self) -> Option<Self> {
        self.times(&b).ok()
    }
    fn checked_abs(self) -> Option<Self> {
        Some(self.magnitude())
    }
    fn signum(self) -> Self {
        self.sign().into()
    }
    fn product(
        a: &Tensor<Self>,
        b: &Tensor<Self>,
        _: bool,
        path: &mut impl SelectPath,
    ) -> TensorResult<Tensor<Self>> {
        path.select(ArrayPath::CheckedProduct, Some(ArrayFallback::Reference));
        let axis = a.shape.len() - 2;
        let (m, k, n) = (a.shape[axis], a.shape[axis + 1], b.shape[axis + 1]);
        let mut shape = a.shape.clone();
        shape[axis + 1] = n;
        let count = volume_checked(&shape)?;
        let mut data = Vec::with_capacity(count);
        for at in 0..count {
            let (row, column) = (at / n, at % n);
            let batch = row / m;
            let mut sum = Self::default();
            for t in 0..k {
                let left = &a.data[a.offset(row * k + t)];
                let right = &b.data[b.offset((batch * k + t) * n + column)];
                let next = left.times(right).and_then(|term| sum.plus(&term));
                sum = next.map_err(TensorFailure::arithmetic)?;
            }
            data.push(sum);
        }
        Tensor::new(shape, data)
    }
}
