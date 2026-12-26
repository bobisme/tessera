// What stock Rust builds have in place of `integer.rs`: an Int is an `i64`, so
// the code generated for a program needs no conversions.
use super::scalar::Binary;

pub(crate) type Integer = i64;

#[derive(Clone, Copy, Debug)]
pub(crate) struct OutsideWord;

impl From<OutsideWord> for String {
    fn from(_: OutsideWord) -> Self {
        unreachable!("an i64 is one word")
    }
}

pub(crate) mod prelude {
    pub(crate) trait Word {
        fn word_or_error(&self) -> Result<i64, super::OutsideWord>;
    }

    impl Word for i64 {
        #[inline(always)]
        fn word_or_error(&self) -> Result<i64, super::OutsideWord> {
            Ok(*self)
        }
    }
}

use super::INT_LIMIT as LIMIT;

#[inline(always)]
pub(crate) fn arithmetic(op: Binary, left: &Integer, right: &Integer) -> Result<Integer, String> {
    op.checked_int(*left, *right).map_err(|error| {
        if op == Binary::Quotient && *right == 0 {
            error
        } else {
            LIMIT.into()
        }
    })
}

pub(crate) fn negated(value: &Integer) -> Result<Integer, String> {
    value.checked_neg().ok_or_else(|| LIMIT.into())
}

pub(crate) fn real(value: &Integer) -> Result<f64, String> {
    Ok(*value as f64)
}

pub(crate) fn single(value: &Integer) -> Result<f32, String> {
    Ok(*value as f32)
}

pub(crate) fn divided(left: &Integer, right: &Integer) -> Result<f64, String> {
    match *right {
        0 => Err("division by zero".into()),
        right => Ok(crate::ratio::quotient(*left, right)),
    }
}
