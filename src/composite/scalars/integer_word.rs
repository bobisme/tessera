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

#[inline(always)]
pub(crate) fn arithmetic(op: Binary, left: &Integer, right: &Integer) -> Result<Integer, String> {
    op.checked_int(*left, *right)
}

pub(crate) fn negated(value: &Integer) -> Option<Integer> {
    value.checked_neg()
}
