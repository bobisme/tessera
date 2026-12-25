//! `÷` of two whole numbers: the same results as `crate::ratio`.
use super::{
    BlockId, Compare, Constant, Edge, Error, Math, Metadata, Op, Terminator, Type, ValueId,
    builder::Builder,
};

const EXACT: i64 = 1 << 53;

/// Emit the F64 nearest to the exact quotient. The divisor is not zero.
/// `small` says which operands are at most 2^53 in size in every run. If one
/// of the others is larger, a loop computes the quotient bit by bit.
pub(crate) fn quotient(
    builder: &mut Builder<'_>,
    block: &mut BlockId,
    operands: [ValueId; 2],
    small: [bool; 2],
    metadata: &Metadata,
) -> Result<ValueId, Error> {
    let mut emit = Emit {
        builder,
        block: *block,
        metadata,
    };
    let value = emit.quotient(operands, small)?;
    *block = emit.block;
    Ok(value)
}

struct Emit<'a, 'module> {
    builder: &'a mut Builder<'module>,
    block: BlockId,
    metadata: &'a Metadata,
}

impl Emit<'_, '_> {
    fn one(&mut self, op: Op) -> Result<ValueId, Error> {
        Ok(self.builder.emit(self.block, op, self.metadata.clone())?[0])
    }

    fn int(&mut self, value: i64) -> Result<ValueId, Error> {
        self.one(Op::Const(Constant::I64(value)))
    }

    fn real(&mut self, value: f64) -> Result<ValueId, Error> {
        self.one(Op::Const(Constant::F64(value.to_bits())))
    }

    fn compare(&mut self, compare: Compare, a: ValueId, b: ValueId) -> Result<ValueId, Error> {
        self.one(Op::Compare(compare, a, b))
    }

    fn block(&mut self, params: &[Type]) -> Result<BlockId, Error> {
        self.builder.block(params, self.metadata.clone())
    }

    fn end(&mut self, exit: Terminator) -> Result<(), Error> {
        self.builder
            .terminate(self.block, exit, self.metadata.clone())
    }

    fn jump(&mut self, to: BlockId, args: Vec<ValueId>) -> Result<(), Error> {
        self.end(Terminator::Jump(Edge::new(to, args)))
    }

    fn branch(&mut self, on: ValueId, yes: BlockId, no: BlockId) -> Result<(), Error> {
        let [yes, no] = [yes, no].map(|to| Edge::new(to, []));
        self.end(Terminator::Branch(on, yes, no))
    }

    fn quotient(&mut self, [n, d]: [ValueId; 2], small: [bool; 2]) -> Result<ValueId, Error> {
        let mut large = None;
        for (value, _) in [n, d].into_iter().zip(small).filter(|(_, small)| !small) {
            let [low, high] = [self.int(-EXACT)?, self.int(EXACT)?];
            let below = self.compare(Compare::Lt, value, low)?;
            let above = self.compare(Compare::Gt, value, high)?;
            let outside = self.one(Op::Select(below, below, above))?;
            large = Some(match large {
                Some(before) => self.one(Op::Select(before, before, outside))?,
                None => outside,
            });
        }
        let Some(large) = large else {
            return self.rounded(n, d);
        };
        let [plain, slow] = [self.block(&[])?, self.block(&[])?];
        let join = self.block(&[Type::F64])?;
        self.branch(large, slow, plain)?;

        self.block = plain;
        let value = self.rounded(n, d)?;
        self.jump(join, vec![value])?;

        self.block = slow;
        let value = self.exact(n, d, plain)?;
        self.jump(join, vec![value])?;

        self.block = join;
        Ok(self.builder.params(join)?[0])
    }

    /// Converts both operands. It is correct if both are small, if the first
    /// one is zero, and if the divisor is 1 or -1.
    fn rounded(&mut self, n: ValueId, d: ValueId) -> Result<ValueId, Error> {
        let [n, d] = [self.one(Op::I64ToF64(n))?, self.one(Op::I64ToF64(d))?];
        self.one(Op::Checked(Math::Div, n, d))
    }

    /// Leaves for `plain` if that is correct too.
    fn exact(&mut self, n: ValueId, d: ValueId, plain: BlockId) -> Result<ValueId, Error> {
        let [zero, one, two] = [self.int(0)?, self.int(1)?, self.int(2)?];
        // Negative sizes, since 2^63 is no Int.
        let mut size = |value| {
            let negative = self.compare(Compare::Lt, value, zero)?;
            let other = self.one(Op::WrapSub(zero, value))?;
            Ok::<_, Error>((negative, self.one(Op::Select(negative, value, other))?))
        };
        let [(n_negative, n), (d_negative, d)] = [size(n)?, size(d)?];
        let minus = self.int(-1)?;
        let nothing = self.compare(Compare::Eq, n, zero)?;
        let unit = self.compare(Compare::Eq, d, minus)?;
        let easy = self.one(Op::Select(nothing, nothing, unit))?;
        let start = self.block(&[])?;
        self.branch(easy, plain, start)?;

        self.block = start;
        let bits = self.one(Op::Checked(Math::Div, n, d))?;
        let whole = self.one(Op::WrapMul(bits, d))?;
        let rest = self.one(Op::WrapSub(n, whole))?;
        let same = self.compare(Compare::Eq, n_negative, d_negative)?;
        let [plus, negative] = [self.real(1.0)?, self.real(-1.0)?];
        let unit = self.one(Op::Select(same, plus, negative))?;

        // The quotient is (bits + rest ÷ d) × unit, with d < rest ≤ 0. Take
        // more bits until there are two after the 53 that an F64 keeps.
        let header = self.block(&[Type::I64, Type::I64, Type::F64])?;
        self.jump(header, vec![bits, rest, unit])?;
        let [bits, rest, unit] = self.builder.params(header)? else {
            unreachable!("three parameters")
        };
        let [bits, rest, unit] = [*bits, *rest, *unit];
        self.block = header;
        let enough = self.int(2 * EXACT)?;
        let more = self.compare(Compare::Lt, bits, enough)?;
        let [next, done] = [self.block(&[])?, self.block(&[])?];
        self.branch(more, next, done)?;

        self.block = next;
        // `rest + rest` could be too large, so compare the halves.
        let missing = self.one(Op::WrapSub(d, rest))?;
        let set = self.compare(Compare::Le, rest, missing)?;
        let after = self.one(Op::WrapSub(rest, missing))?;
        let twice = self.one(Op::WrapAdd(rest, rest))?;
        let rest_next = self.one(Op::Select(set, after, twice))?;
        let bit = self.one(Op::Select(set, one, zero))?;
        let shifted = self.one(Op::WrapAdd(bits, bits))?;
        let bits_next = self.one(Op::WrapAdd(shifted, bit))?;
        let half = self.real(0.5)?;
        let unit_next = self.one(Op::Checked(Math::Mul, unit, half))?;
        self.jump(header, vec![bits_next, rest_next, unit_next])?;

        // An odd last bit says that the quotient is not exact.
        self.block = done;
        let halved = self.one(Op::Checked(Math::Div, bits, two))?;
        let even = self.one(Op::WrapMul(halved, two))?;
        let odd = self.one(Op::WrapAdd(even, one))?;
        let whole = self.compare(Compare::Eq, rest, zero)?;
        let bits = self.one(Op::Select(whole, bits, odd))?;
        let value = self.one(Op::I64ToF64(bits))?;
        self.one(Op::Checked(Math::Mul, value, unit))
    }
}
