//! Ordering kernels: a radix sort for whole vectors and long prefixes, and a
//! bounded heap for short ones.
use super::*;

/// Radix digits. A bucket table fits in the first-level cache, and six digits
/// cover a 64-bit key.
const DIGIT: u32 = 11;
pub(in super::super) const BUCKETS: i64 = 1 << DIGIT;

/// A prefix this many times shorter than its input uses the heap.
const SPARSE: i64 = 32;

/// Private buffers of a radix sort: two of the input's length, then
/// `BUCKETS` counts. The first receives the sorted keys.
pub(super) type Work = [ValueId; 3];

/// Reads the ordering key of an input position.
type Key<'k, 'a, 'b> = &'k dyn Fn(&mut LoopBuilder<'a, 'b>, ValueId) -> Result<ValueId, Error>;

impl<'a, 'b> LoopBuilder<'a, 'b> {
    /// Whether `m` of `n` cells is few enough for the heap. Past that share,
    /// its `log m` steps of random access per kept cell cost more than a
    /// radix sort of the whole input.
    pub(super) fn sparse(&mut self, m: ValueId, n: ValueId) -> Result<ValueId, Error> {
        let bounds = self.sites.bounds.unwrap();
        let excess = self.one(Op::Compare(Compare::Gt, m, n))?;
        self.guard(excess, bounds, None)?;
        let sparse = self.int(SPARSE)?;
        let share = self.calc(Math::Div, n, sparse, bounds)?;
        self.one(Op::Compare(Compare::Le, m, share))
    }

    /// Copy `dest`'s length of cells from `source`, starting at `base`.
    pub(super) fn copy_range(
        &mut self,
        source: ValueId,
        base: ValueId,
        dest: ValueId,
    ) -> Result<(), Error> {
        let n = self.one(Op::Len(dest))?;
        self.repeat(n, |b, i| {
            let at = b.one(Op::WrapAdd(base, i))?;
            let value = b.get(source, at)?;
            b.put(dest, i, value)
        })
    }

    /// Sort `n` keys, ascending, into the first work buffer.
    ///
    /// Each pass scatters the keys by one digit of their distance from the
    /// least key, lowest digit first, and keeps equal digits in order. Digits
    /// above the widest distance are all zero and take no pass, so the work
    /// is linear for every input. The scan that finds the range also notices
    /// input that needs no reordering or only a reversal, as stock does.
    ///
    /// The low `shift` bits of every key must already ascend among keys that
    /// agree above them; the passes skip those bits.
    pub(super) fn radix(
        &mut self,
        n: ValueId,
        shift: u32,
        key: Key<'_, 'a, 'b>,
        [sorted, spare, counts]: Work,
    ) -> Result<(), Error> {
        self.exact_len(sorted, n)?;
        self.exact_len(spare, n)?;
        let buckets = self.int(BUCKETS)?;
        self.exact_len(counts, buckets)?;
        let [zero, one] = [self.int(0)?, self.int(1)?];
        let [least, most] = [self.int(i64::MIN)?, self.int(i64::MAX)?];
        // Least and greatest key, the previous one, then steps down and up.
        let first = [most, least, zero, zero, zero].map(|value| (Type::I64, value));
        let seen = self.folds(n, &first, |b, i, seen| {
            let value = key(b, i)?;
            let first = b.one(Op::Compare(Compare::Eq, i, zero))?;
            let previous = b.one(Op::Select(first, value, seen[2]))?;
            let [lo, hi] = b.widen([seen[0], seen[1]], value)?;
            let mut next = vec![lo, hi, value];
            for (count, compare) in [(seen[3], Compare::Lt), (seen[4], Compare::Gt)] {
                let step = b.one(Op::Compare(compare, value, previous))?;
                let step = b.one(Op::Select(step, one, zero))?;
                next.push(b.one(Op::WrapAdd(count, step))?);
            }
            Ok(next)
        })?;
        let [mut lo, hi, down, up] = [seen[0], seen[1], seen[3], seen[4]];
        let done = self.block(&[])?;
        let ascending = self.one(Op::Compare(Compare::Eq, down, zero))?;
        self.finish_if(ascending, done, |b| {
            b.repeat(n, |b, i| {
                let value = key(b, i)?;
                b.put(sorted, i, value)
            })
        })?;
        let descending = self.one(Op::Compare(Compare::Eq, up, zero))?;
        self.finish_if(descending, done, |b| {
            let last = b.one(Op::WrapSub(n, one))?;
            b.repeat(n, |b, i| {
                let from = b.one(Op::WrapSub(last, i))?;
                let value = key(b, from)?;
                b.put(sorted, i, value)
            })
        })?;
        if shift != 0 {
            // Keep the skipped bits from borrowing out of the digits.
            let unit = self.int(1 << shift)?;
            let high = self.calc(Math::Div, lo, unit, self.sites.bounds.unwrap())?;
            lo = self.one(Op::WrapMul(high, unit))?;
        }
        // The distance is unsigned. A negative word exceeds every `i64`.
        let span = self.one(Op::WrapSub(hi, lo))?;
        let wide = self.one(Op::Compare(Compare::Lt, span, zero))?;
        let passes = (i64::BITS - shift).div_ceil(DIGIT);
        for pass in 0..passes {
            let low = shift + pass * DIGIT;
            if pass != 0 {
                let limit = self.int(1 << low)?;
                let above = self.one(Op::Compare(Compare::Ge, span, limit))?;
                let yes = self.one(Op::Const(Constant::Bool(true)))?;
                let more = self.one(Op::Select(wide, yes, above))?;
                let no = self.one(Op::Const(Constant::Bool(false)))?;
                let settled = self.one(Op::Select(more, no, yes))?;
                self.finish_if(settled, done, |b| {
                    if pass % 2 == 0 {
                        b.copy_range(spare, zero, sorted)?;
                    }
                    Ok(())
                })?;
            }
            let (source, dest) = match pass {
                0 => (None, sorted),
                pass if pass % 2 == 1 => (Some(sorted), spare),
                _ => (Some(spare), sorted),
            };
            let read = |b: &mut Self, i| match source {
                None => key(b, i),
                Some(source) => b.get(source, i),
            };
            self.radix_pass(n, lo, low, &read, dest, counts)?;
        }
        if passes.is_multiple_of(2) {
            self.copy_range(spare, zero, sorted)?;
        }
        self.end(Terminator::Jump(Edge::new(done, [])))?;
        self.current = done;
        Ok(())
    }

    /// One stable counting pass over the digit whose lowest bit is `low`.
    fn radix_pass(
        &mut self,
        n: ValueId,
        lo: ValueId,
        low: u32,
        read: Key<'_, 'a, 'b>,
        dest: ValueId,
        counts: ValueId,
    ) -> Result<(), Error> {
        let [zero, one, buckets] = [self.int(0)?, self.int(1)?, self.int(BUCKETS)?];
        self.repeat(buckets, |b, i| b.put(counts, i, zero))?;
        self.repeat(n, |b, i| {
            let value = read(b, i)?;
            let digit = b.digit(value, lo, low)?;
            let count = b.get(counts, digit)?;
            let count = b.one(Op::WrapAdd(count, one))?;
            b.put(counts, digit, count)
        })?;
        // Replace each count by where its bucket starts.
        self.total(buckets, Type::I64, zero, |b, i, start| {
            let count = b.get(counts, i)?;
            b.put(counts, i, start)?;
            b.one(Op::WrapAdd(start, count))
        })?;
        self.repeat(n, |b, i| {
            let value = read(b, i)?;
            let digit = b.digit(value, lo, low)?;
            let at = b.get(counts, digit)?;
            b.put(dest, at, value)?;
            let next = b.one(Op::WrapAdd(at, one))?;
            b.put(counts, digit, next)
        })
    }

    /// The digit of `value - lo`, an unsigned distance, starting at bit `low`.
    /// Signed division shifts only a nonnegative word, so the top bit is
    /// taken out first and added back to the digit that holds it.
    fn digit(&mut self, value: ValueId, lo: ValueId, low: u32) -> Result<ValueId, Error> {
        let bounds = self.sites.bounds.unwrap();
        let zero = self.int(0)?;
        let distance = self.one(Op::WrapSub(value, lo))?;
        let negative = self.one(Op::Compare(Compare::Lt, distance, zero))?;
        let top = self.int(i64::MIN)?;
        let cleared = self.one(Op::WrapSub(distance, top))?;
        let mut digit = self.one(Op::Select(negative, cleared, distance))?;
        // This never fails. It tells the optimizer that dividing is a shift.
        let impossible = self.one(Op::Compare(Compare::Lt, digit, zero))?;
        self.guard(impossible, bounds, None)?;
        if low != 0 {
            let unit = self.int(1 << low)?;
            digit = self.calc(Math::Div, digit, unit, bounds)?;
        }
        if low + DIGIT < i64::BITS {
            let buckets = self.int(BUCKETS)?;
            let above = self.calc(Math::Div, digit, buckets, bounds)?;
            let above = self.one(Op::WrapMul(above, buckets))?;
            self.one(Op::WrapSub(digit, above))
        } else {
            let high = self.int(1 << (i64::BITS - 1 - low))?;
            let high = self.one(Op::Select(negative, high, zero))?;
            self.one(Op::WrapAdd(digit, high))
        }
    }

    /// If `condition` holds, run `body` and leave through `done`.
    fn finish_if(
        &mut self,
        condition: ValueId,
        done: BlockId,
        body: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let [last, next] = [self.block(&[])?, self.block(&[])?];
        self.end(Terminator::Branch(
            condition,
            Edge::new(last, []),
            Edge::new(next, []),
        ))?;
        self.current = last;
        body(self)?;
        self.end(Terminator::Jump(Edge::new(done, [])))?;
        self.current = next;
        Ok(())
    }
}
