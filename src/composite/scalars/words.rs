//! Arithmetic on two whole numbers without copying them out of their slots.
//! Copying two operands costs more than adding them.
use super::{Binary, Kind, Scalar, Unary};

impl Binary {
    /// The result for two whole numbers, or None if `apply` has to give it:
    /// where the operation fails, and for a result of another type.
    #[inline(always)]
    pub(super) fn words(self, left: i64, right: i64, result: &Kind) -> Option<Scalar> {
        Some(match self {
            Self::Equal => Scalar::Bool(left == right),
            Self::Unequal => Scalar::Bool(left != right),
            Self::Less => Scalar::Bool(left < right),
            Self::LessEqual => Scalar::Bool(left <= right),
            Self::Greater => Scalar::Bool(left > right),
            Self::GreaterEqual => Scalar::Bool(left >= right),
            _ if !result.unbounded() => return None,
            Self::Add => Scalar::int(left.checked_add(right)?),
            Self::Sub => Scalar::int(left.checked_sub(right)?),
            Self::Mul => Scalar::int(left.checked_mul(right)?),
            Self::Quotient => Scalar::int(left.checked_div(right)?),
            Self::Div | Self::QuotientResult => return None,
        })
    }
}

impl Unary {
    /// As `apply`. Negation needs the type of its result: an I64 stops beyond
    /// 64 bits, also when an Int does not (diff 5 of bn-1rkna).
    pub(super) fn apply_as(self, value: Scalar, result: &Kind) -> Result<Scalar, String> {
        match (self, result) {
            (Self::Neg, Kind::I64) => Binary::Sub.apply(Scalar::int(0), value, Kind::I64),
            _ => self.apply(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_agree_with_apply_at_every_boundary() {
        use Binary::*;
        let numbers = [
            i64::MIN,
            i64::MIN + 1,
            -(1 << 32),
            -2,
            -1,
            0,
            1,
            2,
            255,
            1 << 32,
            i64::MAX - 1,
            i64::MAX,
        ];
        let (mut given, mut left_to_apply) = (0, 0);
        for a in numbers {
            for b in numbers {
                let apply = |op: Binary, kind: &Kind| {
                    op.apply(Scalar::int(a), Scalar::int(b), kind.clone())
                };
                for op in [Equal, Unequal, Less, LessEqual, Greater, GreaterEqual] {
                    assert_eq!(
                        op.words(a, b, &Kind::Bool),
                        apply(op, &Kind::Bool).ok(),
                        "{a} {op:?} {b}"
                    );
                }
                for (op, kind) in [Add, Sub, Mul, Quotient]
                    .into_iter()
                    .flat_map(|op| [Kind::INT, Kind::I64].map(|kind| (op, kind)))
                {
                    let words = op.words(a, b, &kind);
                    given += usize::from(words.is_some());
                    left_to_apply += usize::from(words.is_none());
                    let exact = apply(op, &kind).ok();
                    let word = exact.clone().filter(|value| match value {
                        Scalar::Int(value) => value.word_or_error().is_ok(),
                        _ => true,
                    });
                    assert_eq!(words, word, "{a} {op:?} {b} : {kind}");
                    // An Int only stops at a division by zero.
                    let stops = op == Quotient && b == 0;
                    assert!(
                        kind != Kind::INT || exact.is_none() == stops,
                        "{a} {op:?} {b}"
                    );
                }
                let result = Kind::Result(Kind::INT.into(), Kind::String.into());
                for (op, kind) in [
                    (Add, Kind::U8),
                    (Div, Kind::Real),
                    (Mul, Kind::F32),
                    (QuotientResult, result),
                ] {
                    assert_eq!(op.words(a, b, &kind), None, "{op:?} : {kind}");
                }
            }
        }
        assert!(
            given > 500 && left_to_apply > 200,
            "{given} {left_to_apply}"
        );
    }
}
