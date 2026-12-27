use super::{ExecutionFailure, FailureClass, Ty, Value};

#[derive(Debug, PartialEq, Clone, Copy)]
pub(super) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
}

pub(super) fn finite(x: f64) -> Result<f64, String> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err("non-finite F64 result".into())
    }
}

impl Value {
    pub(crate) fn len(&self) -> Option<usize> {
        match self {
            Self::Vector(xs) => Some(xs.len()),
            Self::Reals(xs) => Some(xs.len()),
            Self::Large(value) => value.len(),
            _ => None,
        }
    }

    fn int_at(&self, i: usize) -> i64 {
        match self {
            Self::Vector(xs) => xs[i],
            Self::Int(x) => *x,
            _ => unreachable!("integer operands checked during lowering"),
        }
    }

    fn real_at(&self, i: usize) -> f64 {
        match self {
            Self::Reals(xs) => xs[i],
            Self::Real(x) => *x,
            _ => self.int_at(i) as f64,
        }
    }
}

impl Binary {
    pub(super) fn operation(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "subtract",
            Self::Mul => "multiply",
            Self::Div => "divide",
        }
    }

    pub(super) fn output(self, a: Ty, b: Ty) -> Result<Ty, String> {
        let types = [a, b];
        if types
            .iter()
            .any(|t| matches!(t, Ty::Counts | Ty::Bool | Ty::Tuple))
        {
            return Err(format!(
                "{self:?} requires numeric values, got {a:?} and {b:?}"
            ));
        }
        let vector = types.iter().any(|t| matches!(t, Ty::Vector | Ty::Reals));
        let real = self == Self::Div || types.iter().any(|t| matches!(t, Ty::Real | Ty::Reals));
        Ok(match (vector, real) {
            (true, true) => Ty::Reals,
            (true, false) => Ty::Vector,
            (false, true) => Ty::Real,
            (false, false) => Ty::Int,
        })
    }

    pub(super) fn unequal(self, m: usize, n: usize) -> ExecutionFailure {
        ExecutionFailure::new(
            FailureClass::Bounds,
            self.operation(),
            format!("incompatible lengths {m} and {n}"),
        )
        .with_counts("elements", n, m)
    }

    pub(super) fn apply(self, a: &Value, b: &Value, ty: Ty) -> Result<Value, ExecutionFailure> {
        let arithmetic = |message: String| {
            ExecutionFailure::new(FailureClass::Arithmetic, self.operation(), message)
        };
        let len = match (a.len(), b.len()) {
            (Some(m), Some(n)) if m != n => return Err(self.unequal(m, n)),
            (x, y) => x.or(y).unwrap_or(1),
        };
        let integer = |i| {
            let (x, y) = (a.int_at(i), b.int_at(i));
            match self {
                Self::Add => x.checked_add(y),
                Self::Sub => x.checked_sub(y),
                Self::Mul => x.checked_mul(y),
                Self::Div => unreachable!("division returns real"),
            }
            .ok_or_else(|| arithmetic(format!("integer overflow at index {i}")))
        };
        let whole = |v: &Value| matches!(v, Value::Int(_) | Value::Vector(_));
        let quotient = self == Self::Div && whole(a) && whole(b);
        let real = |i| {
            if quotient {
                return match b.int_at(i) {
                    0 => Err(arithmetic(format!("division by zero at index {i}"))),
                    y => Ok(crate::ratio::quotient(a.int_at(i), y)),
                };
            }
            let (x, y) = (a.real_at(i), b.real_at(i));
            finite(match self {
                Self::Add => x + y,
                Self::Sub => x - y,
                Self::Mul => x * y,
                Self::Div if y == 0.0 => {
                    return Err(arithmetic(format!("division by zero at index {i}")));
                }
                Self::Div => x / y,
            })
            .map_err(arithmetic)
        };
        Ok(match ty {
            Ty::Int => Value::Int(integer(0)?),
            Ty::Real => Value::Real(real(0)?),
            Ty::Vector => Value::Vector((0..len).map(integer).collect::<Result<_, _>>()?),
            Ty::Reals => Value::Reals((0..len).map(real).collect::<Result<_, _>>()?),
            Ty::Counts | Ty::Bool | Ty::Tuple => unreachable!("numeric output"),
        })
    }
}

#[test]
fn broadcast_and_failures() {
    use super::{Graph, Op};
    let mut g = Graph::default();
    let s = g.push(0, Op::Sum, 1).unwrap();
    let n = g.push(0, Op::Length, 1).unwrap();
    let mean = g.push(s, Op::Binary(Binary::Div, n), 1).unwrap();
    let d = g.push(0, Op::Binary(Binary::Sub, mean), 2).unwrap();
    assert_eq!(
        g.evaluate(vec![2, 3]).unwrap()[d],
        Value::Reals(vec![-0.5, 0.5])
    );
    assert!(g.evaluate(vec![]).unwrap_err().contains("division by zero"));
    // The sum needs more than 64 bits, and the mean rounds once.
    assert_eq!(
        g.evaluate(vec![i64::MAX, 1]).unwrap()[mean],
        Value::Real(4611686018427387904.0)
    );
    let first = g.push(0, Op::Take(1), 3).unwrap();
    g.push(0, Op::Binary(Binary::Add, first), 4).unwrap();
    assert!(
        g.evaluate(vec![1, 2])
            .unwrap_err()
            .contains("incompatible lengths 2 and 1")
    );
    assert!(g.push(s, Op::Sum, 5).is_err());
    assert!(
        Binary::Mul
            .apply(&Value::Int(i64::MIN), &Value::Int(-1), Ty::Int)
            .is_err()
    );
}
