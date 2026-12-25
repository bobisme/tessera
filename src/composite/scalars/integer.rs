//! The value of an Int in the interpreter. For now it is one 64-bit word.
//! Diff 5 of bn-1rkna adds a second, private form for larger numbers.
//!
//! A place that can only use a word says so by calling `word_or_error`. It
//! refuses a larger number with `?`, or handles the error where a larger number
//! has a meaning, such as an index that is out of bounds. Those calls are
//! the list to go through when larger numbers arrive.
//!
//! Stock Rust builds compile the same runtime files against
//! `integer_word.rs`, where an Int stays a word.
use super::runtime::Binary;
use crate::{ExecutionFailure, modules::ProviderError};
use std::fmt;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Integer(i64);

/// The number needs more than 64 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutsideWord;

pub(super) const OUTSIDE_WORD: &str = "this operation takes an Int of at most 64 bits";

/// The files that stock builds share import this, for the trait that gives
/// `word_or_error` to an `i64` there.
pub(crate) mod prelude {}

impl Integer {
    /// The number as one word, or an error if it needs more.
    #[inline(always)]
    pub(crate) fn word_or_error(&self) -> Result<i64, OutsideWord> {
        Ok(self.0)
    }
}

/// `+ - ×` and `quotient` of two Ints.
#[inline(always)]
pub(super) fn arithmetic(op: Binary, left: &Integer, right: &Integer) -> Result<Integer, String> {
    op.checked_int(left.0, right.0).map(Integer)
}

/// The same for an I64, which stops beyond 64 bits.
#[inline(always)]
pub(super) fn sized_arithmetic(
    op: Binary,
    left: &Integer,
    right: &Integer,
) -> Result<Integer, String> {
    let (left, right) = (left.word_or_error()?, right.word_or_error()?);
    op.checked_int(left, right).map(Integer)
}

pub(super) fn negated(value: &Integer) -> Option<Integer> {
    value.0.checked_neg().map(Integer)
}

impl From<i64> for Integer {
    #[inline(always)]
    fn from(value: i64) -> Self {
        Self(value)
    }
}

/// For counters. What they count is in memory, so they stay far below 2^63.
impl std::ops::AddAssign<i64> for Integer {
    fn add_assign(&mut self, more: i64) {
        self.0 += more;
    }
}

impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// As for an `i64`: generated Rust and reports contain this text.
impl fmt::Debug for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for OutsideWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(OUTSIDE_WORD)
    }
}

impl From<OutsideWord> for String {
    fn from(outside: OutsideWord) -> Self {
        outside.to_string()
    }
}

impl From<OutsideWord> for super::Exit {
    fn from(outside: OutsideWord) -> Self {
        ExecutionFailure::from(outside).into()
    }
}

impl From<OutsideWord> for ProviderError {
    fn from(outside: OutsideWord) -> Self {
        ExecutionFailure::from(outside).into()
    }
}

impl From<OutsideWord> for ExecutionFailure {
    /// The step that asked for the word adds its name and place.
    fn from(outside: OutsideWord) -> Self {
        let mut failure = Self::new(
            crate::FailureClass::ResourceLimit,
            "integer",
            outside.to_string(),
        );
        failure.operation = None;
        failure
    }
}
