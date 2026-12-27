//! The value of an Int in the interpreter: a number of any size up to
//! [`MAX_BITS`]. This is the only file that names the crate for large numbers.
//!
//! A number that fits in 64 bits is always a `Word`, so each number has one
//! form, and equality, order and hashing follow from it.
//!
//! A place that can only use a word says so by calling `word_or_error`. It
//! refuses a larger number with `?`, or handles the error where a larger number
//! has a meaning, such as an index that is out of bounds.
//!
//! Stock Rust builds compile the same runtime files against
//! `integer_word.rs`, where an Int stays a word.
use super::runtime::Binary;
use crate::{ExecutionFailure, FailureClass, modules::ProviderError};
use num_bigint::{BigInt, Sign};
use num_traits::FromPrimitive;
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

/// The largest number has this many bits, about five million digits. A product
/// of that size takes less than a second, and without a limit a loop that
/// squares a number takes all memory.
pub(crate) const MAX_BITS: u64 = 1 << 24;

pub(crate) const TOO_LARGE: &str =
    "this Int needs more than 16777216 bits (about 5 million digits), the largest size of an Int";

#[derive(Clone, PartialEq, Eq)]
enum Form {
    Word(i64),
    /// Never a number that fits in a word.
    Large(Arc<BigInt>),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Integer(Form);

impl Hash for Integer {
    /// A word hashes as an i64. A number has only one form, so equal numbers
    /// hash alike.
    #[inline(always)]
    fn hash<H: Hasher>(&self, state: &mut H) {
        match &self.0 {
            Form::Word(word) => word.hash(state),
            Form::Large(large) => large.hash(state),
        }
    }
}

/// The number needs more than 64 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutsideWord;

pub(super) const OUTSIDE_WORD: &str = "this operation takes an Int of at most 64 bits";

/// The files that stock builds share import this, for the trait that gives
/// `word_or_error` to an `i64` there.
pub(crate) mod prelude {}

/// Why a number has no F64.
pub(crate) const ABOVE_F64: &str = "this Int is larger than every F64";

const ABOVE_F32: &str = "this Int is larger than every F32";

/// Whether an operation stopped because a number is too large, and not because
/// it is wrong. Such a failure has a class of its own. The index of an item can
/// follow the text.
pub(crate) fn is_limit(message: &str) -> bool {
    message.starts_with(TOO_LARGE) || message.starts_with(OUTSIDE_WORD)
}

impl Integer {
    /// The number as one word, or an error if it needs more.
    #[inline(always)]
    pub(crate) fn word_or_error(&self) -> Result<i64, OutsideWord> {
        match self.0 {
            Form::Word(word) => Ok(word),
            Form::Large(_) => Err(OutsideWord),
        }
    }

    fn new(value: BigInt) -> Self {
        Self(match i64::try_from(&value) {
            Ok(word) => Form::Word(word),
            Err(_) => Form::Large(value.into()),
        })
    }

    /// The same, for a result that can have one bit too many.
    fn checked(value: BigInt) -> Result<Self, String> {
        if value.bits() > MAX_BITS {
            return Err(TOO_LARGE.into());
        }
        Ok(Self::new(value))
    }

    fn big(&self) -> BigInt {
        match &self.0 {
            Form::Word(word) => BigInt::from(*word),
            Form::Large(value) => value.as_ref().clone(),
        }
    }

    fn bits(&self) -> u64 {
        match &self.0 {
            Form::Word(word) => 64 - u64::from(word.unsigned_abs().leading_zeros()),
            Form::Large(value) => value.bits(),
        }
    }

    pub(crate) fn sign(&self) -> i64 {
        match &self.0 {
            Form::Word(word) => word.signum(),
            Form::Large(value) if value.sign() == Sign::Minus => -1,
            Form::Large(_) => 1,
        }
    }

    pub(crate) fn magnitude(&self) -> Self {
        if self.sign() < 0 {
            opposite(self)
        } else {
            self.clone()
        }
    }

    /// Words of 64 bits that the number has beyond a `Scalar`: 0 if it is one.
    pub(crate) fn extra_words(&self) -> usize {
        match &self.0 {
            Form::Word(_) => 0,
            Form::Large(value) => value.bits().div_ceil(64) as usize,
        }
    }

    /// The whole part of a finite F64.
    pub(crate) fn from_f64(value: f64) -> Self {
        Self::new(BigInt::from_f64(value).unwrap_or_default())
    }

    pub(super) fn is_zero(&self) -> bool {
        matches!(self.0, Form::Word(0))
    }

    /// The nearest F64, ties to even, or None above the range of F64.
    pub(crate) fn to_f64(&self) -> Option<f64> {
        match &self.0 {
            Form::Word(word) => Some(*word as f64),
            Form::Large(value) => {
                let (top, shift) = leading(value);
                scaled(top, shift).filter(|x| x.is_finite())
            }
        }
    }

    /// The nearest F32, rounded once.
    pub(super) fn to_f32(&self) -> Option<f32> {
        match &self.0 {
            Form::Word(word) => Some(*word as f32),
            Form::Large(value) => {
                let (top, shift) = leading(value);
                // The top 64 bits round to 24 in one step, and above 2^64 the
                // rest of the way is a power of two.
                let near = f64::from(top as f32);
                let value = near * 2f64.powi(i32::try_from(shift).ok().filter(|s| *s < 200)?);
                Some(value as f32).filter(|x| x.is_finite())
            }
        }
    }

    /// The bits that are set in both, with a negative number as in two's
    /// complement: an endless row of ones in front.
    pub(super) fn and(&self, other: &Self) -> Self {
        match (&self.0, &other.0) {
            (Form::Word(a), Form::Word(b)) => (a & b).into(),
            _ => Self::new(self.big() & other.big()),
        }
    }
}

/// The top 64 bits, the last of which is also set if any bit after them is, and
/// how many bits follow.
fn leading(value: &BigInt) -> (i128, u64) {
    let shift = value.bits().saturating_sub(64);
    let part = value.magnitude() >> shift;
    let mut top = part.iter_u64_digits().next().unwrap_or(0);
    if value.trailing_zeros().is_some_and(|zeros| zeros < shift) {
        top |= 1;
    }
    let top = i128::from(top);
    (
        if value.sign() == Sign::Minus {
            -top
        } else {
            top
        },
        shift,
    )
}

/// `top × 2^shift`, rounded once, or None far above the range of F64.
fn scaled(top: i128, shift: u64) -> Option<f64> {
    let shift = i32::try_from(shift).ok().filter(|shift| *shift < 1100)?;
    // In two factors, since one alone may be infinite.
    Some(top as f64 * 2f64.powi(shift / 2) * 2f64.powi(shift - shift / 2))
}

/// `+ - ×` and `quotient` of two Ints.
#[inline(always)]
pub(super) fn arithmetic(op: Binary, left: &Integer, right: &Integer) -> Result<Integer, String> {
    if let (Form::Word(a), Form::Word(b)) = (&left.0, &right.0)
        && let Some(word) = match op {
            Binary::Add => a.checked_add(*b),
            Binary::Sub => a.checked_sub(*b),
            Binary::Mul => a.checked_mul(*b),
            Binary::Quotient => a.checked_div(*b),
            _ => None,
        }
    {
        return Ok(word.into());
    }
    beyond(op, left, right)
}

/// An operation on numbers of any size, or with a result of any size.
#[cold]
fn beyond(op: Binary, left: &Integer, right: &Integer) -> Result<Integer, String> {
    use Form::{Large, Word};
    match (op, &left.0, &right.0) {
        (Binary::Quotient, _, Word(0)) => Err("division by zero".into()),
        // Two words give at most two.
        (_, Word(a), Word(b)) => {
            let (a, b) = (i128::from(*a), i128::from(*b));
            Ok(Integer::new(BigInt::from(match op {
                Binary::Add => a + b,
                Binary::Sub => a - b,
                Binary::Mul => a * b,
                Binary::Quotient => a / b,
                _ => unreachable!("integer result"),
            })))
        }
        (Binary::Add, Large(a), Large(b)) => Integer::checked(a.as_ref() + b.as_ref()),
        (Binary::Add, Large(a), Word(b)) | (Binary::Add, Word(b), Large(a)) => {
            Integer::checked(a.as_ref() + *b)
        }
        (Binary::Sub, Large(a), Large(b)) => Integer::checked(a.as_ref() - b.as_ref()),
        (Binary::Sub, Large(a), Word(b)) => Integer::checked(a.as_ref() - *b),
        (Binary::Sub, Word(a), Large(b)) => Integer::checked(*a - b.as_ref()),
        (Binary::Mul, ..) => {
            // A product has the bits of both, or one less. This stops before
            // the work, which grows faster than the size.
            if left.bits() + right.bits() > MAX_BITS + 1 {
                return Err(TOO_LARGE.into());
            }
            Integer::checked(match (&left.0, &right.0) {
                (Large(a), Large(b)) => a.as_ref() * b.as_ref(),
                (Large(a), Word(b)) | (Word(b), Large(a)) => a.as_ref() * *b,
                (Word(_), Word(_)) => unreachable!("two words are above"),
            })
        }
        // Both round toward zero.
        (Binary::Quotient, Large(a), Large(b)) => Ok(Integer::new(match power_of_two(b) {
            // The general division takes time with the product of both sizes.
            Some(places) => {
                let size = BigInt::from(a.magnitude() >> places);
                if a.sign() == b.sign() { size } else { -size }
            }
            None => a.as_ref() / b.as_ref(),
        })),
        (Binary::Quotient, Large(a), Word(b)) => Ok(Integer::new(a.as_ref() / *b)),
        // Only -2^63 has the size of the smallest large number.
        (Binary::Quotient, Word(a), Large(b)) => Ok(Integer::new(BigInt::from(*a) / b.as_ref())),
        _ => unreachable!("integer result"),
    }
}

fn power_of_two(value: &BigInt) -> Option<u64> {
    let zeros = value.trailing_zeros()?;
    (zeros + 1 == value.bits()).then_some(zeros)
}

pub(crate) fn add(left: &Integer, right: &Integer) -> Result<Integer, String> {
    arithmetic(Binary::Add, left, right)
}

pub(crate) fn subtract(left: &Integer, right: &Integer) -> Result<Integer, String> {
    arithmetic(Binary::Sub, left, right)
}

pub(crate) fn multiply(left: &Integer, right: &Integer) -> Result<Integer, String> {
    arithmetic(Binary::Mul, left, right)
}

/// Whether an operation reads words and gives one, so it has no extra cost.
#[inline(always)]
pub(super) fn stays_word(op: Binary, left: &Integer, right: &Integer) -> bool {
    let (Form::Word(a), Form::Word(b)) = (&left.0, &right.0) else {
        return false;
    };
    match op {
        Binary::Add => a.checked_add(*b).is_some(),
        Binary::Sub => a.checked_sub(*b).is_some(),
        Binary::Mul => a.checked_mul(*b).is_some(),
        // Only -2^63 by -1 gives more, which costs nothing worth a count.
        _ => true,
    }
}

/// How many steps of work an operation is, beyond the one that each has: the
/// words that it reads, and for × and `quotient` the product of both lengths.
/// A long product takes less, so the count stops there.
pub(super) fn work(op: Binary, left: &Integer, right: &Integer) -> usize {
    const LONG: usize = 1 << 20;
    let (a, b) = (left.extra_words(), right.extra_words());
    match op {
        _ if a.max(b) == 0 => 0,
        Binary::Mul | Binary::Quotient => {
            let all = a.max(1).saturating_mul(b.max(1));
            all.min(LONG.max(a.saturating_add(b)))
        }
        _ => a + b,
    }
}

/// Words of memory that the result can take beyond a `Scalar`.
pub(super) fn result_words(op: Binary, left: &Integer, right: &Integer) -> usize {
    let (a, b) = (left.bits(), right.bits());
    let bits = match op {
        Binary::Add | Binary::Sub => a.max(b) + 1,
        Binary::Mul => a + b,
        Binary::Quotient => a,
        _ => 0,
    };
    // 63 bits and a sign are a word.
    if bits < 64 {
        0
    } else {
        bits.div_ceil(64) as usize
    }
}

/// The same for an I64, which stops beyond 64 bits.
#[inline(always)]
pub(super) fn sized_arithmetic(
    op: Binary,
    left: &Integer,
    right: &Integer,
) -> Result<Integer, String> {
    let (left, right) = (left.word_or_error()?, right.word_or_error()?);
    op.checked_int(left, right).map(Integer::from)
}

pub(super) fn negated(value: &Integer) -> Result<Integer, String> {
    Ok(opposite(value))
}

fn opposite(value: &Integer) -> Integer {
    match &value.0 {
        Form::Word(word) => match word.checked_neg() {
            Some(word) => word.into(),
            None => Integer::new(-BigInt::from(*word)),
        },
        Form::Large(value) => Integer::new(-value.as_ref()),
    }
}

/// `toF64` and `toF32`.
pub(super) fn real(value: &Integer) -> Result<f64, String> {
    value.to_f64().ok_or_else(|| ABOVE_F64.into())
}

pub(super) fn single(value: &Integer) -> Result<f32, String> {
    value.to_f32().ok_or_else(|| ABOVE_F32.into())
}

/// `÷` of two Ints.
pub(super) fn divided(left: &Integer, right: &Integer) -> Result<f64, String> {
    if right.is_zero() {
        return Err("division by zero".into());
    }
    ratio(left, right).ok_or_else(|| "non-finite F64 value".into())
}

/// `left ÷ right`: the F64 nearest to the exact quotient, ties to even. The
/// divisor is not 0.
pub(crate) fn ratio(left: &Integer, right: &Integer) -> Option<f64> {
    if let (Form::Word(a), Form::Word(b)) = (&left.0, &right.0) {
        return Some(crate::ratio::quotient(*a, *b));
    }
    let (a, b) = (left.big(), right.big());
    if a.sign() == Sign::NoSign {
        return Some(0.0);
    }
    // Enough bits for 65 in the quotient, whose last one then says whether
    // anything follows.
    let up = (b.bits() + 66).saturating_sub(a.bits());
    let down = (a.bits()).saturating_sub(b.bits() + 66);
    let divisor = b.magnitude() << down;
    let (quotient, rest) = {
        let dividend = a.magnitude() << up;
        (&dividend / &divisor, &dividend % &divisor)
    };
    let sticky = u128::from(rest.bits() != 0);
    let digits = quotient.iter_u64_digits().enumerate();
    let bits = digits.fold(0u128, |all, (at, digit)| {
        all | u128::from(digit) << (64 * at)
    }) | sticky;
    let size = if up > 0 {
        // The quotient of a word and a huge number can be below every F64.
        let up = i32::try_from(up).ok().filter(|up| *up < 2400);
        up.map_or(0.0, |up| subnormal(bits, up))
    } else {
        let down = i32::try_from(down).ok().filter(|down| *down < 1100)?;
        bits as f64 * 2f64.powi(down / 2) * 2f64.powi(down - down / 2)
    };
    let size = Some(size).filter(|x| x.is_finite())?;
    Some(if a.sign() == b.sign() { size } else { -size })
}

/// `bits × 2^-down`, rounded once also where an F64 has fewer digits.
fn subnormal(bits: u128, down: i32) -> f64 {
    let length = 128 - bits.leading_zeros() as i32;
    // The last bit of an F64 below 2^-1022 is worth 2^-1074.
    let lost = down - 1074;
    let (mut bits, mut down) = (bits, down);
    if length - down < -1021 && lost > 0 {
        if lost > 127 {
            return 0.0;
        }
        let (kept, rest) = (bits >> lost, bits & ((1 << lost) - 1));
        let half = 1u128 << (lost - 1);
        bits = kept + u128::from(rest > half || rest == half && kept & 1 == 1);
        down = 1074;
    }
    bits as f64 * 2f64.powi(-(down / 2)) * 2f64.powi(-(down - down / 2))
}

impl From<i64> for Integer {
    #[inline(always)]
    fn from(value: i64) -> Self {
        Self(Form::Word(value))
    }
}

/// For counters. What they count is in memory, so they stay words.
impl std::ops::AddAssign<i64> for Integer {
    fn add_assign(&mut self, more: i64) {
        *self = match &self.0 {
            Form::Word(word) => Self::new((i128::from(*word) + i128::from(more)).into()),
            Form::Large(value) => Self::new(value.as_ref() + more),
        };
    }
}

impl PartialOrd for Integer {
    #[inline(always)]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Integer {
    #[inline(always)]
    fn cmp(&self, other: &Self) -> Ordering {
        match (&self.0, &other.0) {
            (Form::Word(a), Form::Word(b)) => a.cmp(b),
            (Form::Large(a), Form::Large(b)) => a.cmp(b),
            // A large number lies beyond every word, on the side of its sign.
            (Form::Large(_), Form::Word(_)) => self.sign().cmp(&0),
            (Form::Word(_), Form::Large(_)) => 0.cmp(&other.sign()),
        }
    }
}

impl fmt::Display for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Form::Word(word) => word.fmt(f),
            Form::Large(value) => value.fmt(f),
        }
    }
}

/// As for an `i64`: generated Rust and reports contain this text.
impl fmt::Debug for Integer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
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
        let mut failure = Self::new(FailureClass::ResourceLimit, "integer", outside.to_string());
        failure.operation = None;
        failure
    }
}
