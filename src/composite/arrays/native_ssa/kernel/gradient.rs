//! Reverse of sum(x*x) and sum(abs x). Each edge of the square accumulates
//! separately into the target.
use super::*;

impl LoopBuilder<'_, '_> {
    pub(super) fn gradient_square(
        &mut self,
        source: ValueId,
        dest: ValueId,
        element: Scalar,
    ) -> Result<(), Error> {
        let zero = self.zero(element)?;
        let site = self.sites.arithmetic.unwrap();
        self.reverse_elements(source, dest, |b, x, i| {
            // The reference accumulates into +0 twice, in edge order. Do not
            // replace this with x+x: that changes the sign of zero.
            let first = b.checked(Math::Add, zero, x, site, i)?;
            b.checked(Math::Add, first, x, site, i)
        })
    }

    /// `+0 + 1 × sign(x)` is exact and finite; only a zero primal fails.
    pub(super) fn gradient_abs(
        &mut self,
        source: ValueId,
        dest: ValueId,
        element: Scalar,
    ) -> Result<(), Error> {
        let zero = self.zero(element)?;
        let [up, down] = match element {
            Scalar::F32 => [1f32, -1.].map(|x| Constant::F32(x.to_bits())),
            Scalar::F64 => [1f64, -1.].map(|x| Constant::F64(x.to_bits())),
            _ => unreachable!("reverse kernels are floating point"),
        };
        let up = self.one(Op::Const(up))?;
        let down = self.one(Op::Const(down))?;
        let site = self.sites.arithmetic.unwrap();
        self.reverse_elements(source, dest, |b, x, i| {
            let undefined = b.one(Op::Compare(Compare::Eq, x, zero))?;
            b.guard(undefined, site, Some(i))?;
            let positive = b.one(Op::Compare(Compare::Gt, x, zero))?;
            b.one(Op::Select(positive, up, down))
        })
    }

    /// Store one adjoint per primal element in logical order.
    fn reverse_elements(
        &mut self,
        source: ValueId,
        dest: ValueId,
        adjoint: impl Fn(&mut Self, ValueId, ValueId) -> Result<ValueId, Error>,
    ) -> Result<(), Error> {
        let n = self.one(Op::Len(source))?;
        self.exact_len(dest, n)?;
        let dest_len = self.one(Op::Len(dest))?;
        self.fold(n, None, |b, i, _| {
            let lower = b.int(0)?;
            let negative = b.one(Op::Compare(Compare::Lt, i, lower))?;
            b.guard(negative, b.sites.bounds.unwrap(), Some(i))?;
            let x = b.load(source, i, i)?;
            let value = adjoint(b, x, i)?;
            // The storage verifier tracks per-buffer bounds rather than
            // inferring them from the prior length-equality check.
            let outside = b.one(Op::Compare(Compare::Ge, i, dest_len))?;
            b.guard(outside, b.sites.bounds.unwrap(), Some(i))?;
            b.store(dest, i, value, i)?;
            Ok(None)
        })?;
        Ok(())
    }
}
