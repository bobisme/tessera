//! Fieldwise equality of values, as `derive` would give. The last field of a
//! nested value is compared by a loop, so a long chain needs no more stack than
//! a short one.
use super::runtime::Scalar;
use crate::shared::Arc;

/// Compare all but the last item, and return the two last ones.
fn split<'a, T: PartialEq>(left: &'a [T], right: &'a [T]) -> Option<(&'a T, &'a T)> {
    let ((left, before), (right, other)) = (left.split_last()?, right.split_last()?);
    (before == other).then_some((left, right))
}

impl PartialEq for Scalar {
    fn eq(&self, other: &Self) -> bool {
        let (mut left, mut right) = (self, other);
        loop {
            (left, right) = match (left, right) {
                (Self::Tuple(a), Self::Tuple(b)) => match split(a, b) {
                    Some(last) => last,
                    None => return a.is_empty() && b.is_empty(),
                },
                (Self::Variant(kind, case, a), Self::Variant(other, name, b)) => {
                    if kind != other || case != name {
                        return false;
                    }
                    match split(a, b) {
                        Some(last) => last,
                        None => return a.is_empty() && b.is_empty(),
                    }
                }
                (Self::Record(a), Self::Record(b)) => match split_record(a, b) {
                    Some(last) => last,
                    None => return a.is_empty() && b.is_empty(),
                },
                (Self::Option(Some(a)), Self::Option(Some(b)))
                | (Self::Result(Ok(a)), Self::Result(Ok(b)))
                | (Self::Result(Err(a)), Self::Result(Err(b))) => (&**a, &**b),
                (Self::Branded(brand, a), Self::Branded(other, b)) if brand == other => {
                    (&**a, &**b)
                }
                (
                    Self::Transition { stop, state: a },
                    Self::Transition {
                        stop: other,
                        state: b,
                    },
                ) if stop == other => (&**a, &**b),
                (left, right) => return flat(left, right),
            }
        }
    }
}

type Field = (Arc<str>, Scalar);

fn split_record<'a>(left: &'a [Field], right: &'a [Field]) -> Option<(&'a Scalar, &'a Scalar)> {
    let ((left, before), (right, other)) = (left.split_last()?, right.split_last()?);
    (left.0 == right.0 && before == other).then_some((&left.1, &right.1))
}

/// Equality where no single last field is left to compare. It names every case,
/// so a new one does not compile until it is added.
fn flat(left: &Scalar, right: &Scalar) -> bool {
    use Scalar::*;
    macro_rules! same {
        ($($case:ident($($a:ident $b:ident),+)),+ $(,)?) => {
            match left {
                $($case($($a),+) => {
                    matches!(right, $case($($b),+) if ($($a,)+) == ($($b,)+))
                })+
                Unit => matches!(right, Unit),
                Dense { shape, cells } => {
                    matches!(right, Dense { shape: s, cells: c } if (shape, cells) == (s, c))
                }
                Option(a) => a.is_none() && matches!(right, Option(None)),
                // The loop compares two that agree so far.
                Result(_) | Tuple(_) | Record(_) | Variant(..) | Branded(..) | Transition { .. } => {
                    false
                }
            }
        };
    }
    same!(
        Int(a b),
        Real(a b),
        F32(a b),
        Bool(a b),
        Rune(a b),
        String(a b),
        Bytes(a b),
        Seq(a b),
        Map(a b),
        Set(a b),
        Stream(a b),
        Utf8Error(a b),
        IoError(a b),
        RandomKey(a b),
        RandomSeedError(a b),
        EntropyError(a b),
        SecretBytes(a b),
        SigningKey(a b),
        Duration(a b),
        Instant(a b),
        Timestamp(a b),
        Task(a b, c d),
        Sender(a b),
        Receiver(a b),
        OwnedFile(a b, c d),
        NativeString(a b),
        Path(a b),
        NetHandle(a b),
        Fragments(a b),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuple(items: &[Scalar]) -> Scalar {
        Scalar::Tuple(Arc::from(items))
    }

    fn record(fields: &[(&str, i64)]) -> Scalar {
        let fields = fields
            .iter()
            .map(|&(name, n)| (Arc::from(name), Scalar::int(n)));
        Scalar::Record(fields.collect())
    }

    #[test]
    fn every_field_counts() {
        let int = Scalar::int;
        let some = |value| Scalar::Option(Some(Arc::new(value)));
        let ok = |value| Scalar::Result(Ok(Arc::new(value)));
        let err = |value| Scalar::Result(Err(Arc::new(value)));
        let turn = |stop, n| Scalar::Transition {
            stop,
            state: Arc::new(int(n)),
        };
        let values = [
            int(1),
            int(2),
            Scalar::Real(1.0),
            Scalar::Unit,
            Scalar::Bool(true),
            Scalar::Task(1, 2),
            Scalar::Task(1, 3),
            Scalar::Task(2, 2),
            Scalar::Option(None),
            some(int(1)),
            some(int(2)),
            some(Scalar::Option(None)),
            ok(int(1)),
            err(int(1)),
            ok(int(2)),
            tuple(&[]),
            tuple(&[int(1)]),
            tuple(&[int(2)]),
            tuple(&[int(1), int(2)]),
            tuple(&[int(2), int(2)]),
            tuple(&[int(1), int(1)]),
            tuple(&[int(1), tuple(&[int(2)])]),
            record(&[]),
            record(&[("a", 1)]),
            record(&[("a", 2)]),
            record(&[("b", 1)]),
            record(&[("a", 1), ("b", 1)]),
            record(&[("a", 2), ("b", 1)]),
            record(&[("c", 1), ("b", 1)]),
            turn(true, 1),
            turn(false, 1),
            turn(true, 2),
        ];
        for (at, left) in values.iter().enumerate() {
            for (to, right) in values.iter().enumerate() {
                assert_eq!(*left == *right, at == to, "{left:?} and {right:?}");
            }
        }
        let nan = Scalar::Real(f64::NAN);
        assert!(tuple(&[nan.clone()]) != tuple(&[nan]));
        assert!(Scalar::Real(0.0) == Scalar::Real(-0.0));
    }
}
