//! Reverse of sum(x*x): each edge accumulates separately into the target.
use super::*;

impl LoopBuilder<'_, '_> {
    pub(super) fn gradient_square(
        &mut self,
        source: ValueId,
        dest: ValueId,
        element: Scalar,
    ) -> Result<(), Error> {
        let n = self.one(Op::Len(source))?;
        self.exact_len(dest, n)?;
        let dest_len = self.one(Op::Len(dest))?;
        let zero = self.zero(element)?;
        let site = self.sites.arithmetic.unwrap();
        self.fold(n, None, |b, i, _| {
            let lower = b.int(0)?;
            let negative = b.one(Op::Compare(Compare::Lt, i, lower))?;
            b.guard(negative, b.sites.bounds.unwrap(), Some(i))?;
            let x = b.load(source, i, i)?;
            // The reference accumulates into +0 twice, in edge order. Do not
            // replace this with x+x: that changes the sign of zero.
            let first = b.checked(Math::Add, zero, x, site, i)?;
            let second = b.checked(Math::Add, first, x, site, i)?;
            // The storage verifier tracks per-buffer bounds rather than
            // inferring them from the prior length-equality check.
            let outside = b.one(Op::Compare(Compare::Ge, i, dest_len))?;
            b.guard(outside, b.sites.bounds.unwrap(), Some(i))?;
            b.store(dest, i, second, i)?;
            Ok(None)
        })?;
        Ok(())
    }
}
