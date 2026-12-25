//! Typed interpreter bridge for the edition's `std.time` declarations.
use super::{Kind, Scalar};
use crate::modules::{Duration, EffectBindings, ProviderError, TimeOp, Timestamp};

impl TimeOp {
    pub(super) fn kind<'a>(self, actual: impl Iterator<Item = &'a Kind>) -> Result<Kind, String> {
        use Kind::*;
        use TimeOp as Op;
        let (args, result): (&[Kind], Kind) = match self {
            Op::Nanoseconds | Op::Milliseconds | Op::Seconds => (&[Kind::INT], Duration),
            Op::AsNanoseconds => (&[Duration], Kind::INT),
            Op::AddDuration | Op::SubtractDuration => (&[Duration, Duration], Duration),
            Op::After => (&[Instant, Duration], Instant),
            Op::Since => (&[Instant, Instant], Duration),
            Op::Reached => (&[Instant, Instant], Bool),
            Op::FromUnixNanoseconds => (&[Kind::INT], Timestamp),
            Op::UnixNanoseconds => (&[Timestamp], Kind::INT),
            Op::FormatTimestamp => (&[Timestamp, String, String], String),
            Op::MonotonicNow => (&[], Instant),
            Op::WallNow => (&[], Timestamp),
            Op::Sleep => (&[Duration], Unit),
            Op::SleepUntil => (&[Instant], Unit),
        };
        for (index, (expected, actual)) in args.iter().zip(actual).enumerate() {
            actual.require_public(self.name())?;
            if !expected.accepts(actual) {
                return Err(format!(
                    "{} expects argument {} of type {expected}, got {actual}",
                    self.name(),
                    index + 1,
                ));
            }
        }
        Ok(result)
    }

    pub(super) fn apply(
        self,
        args: [&Scalar; 3],
        provider: Option<&mut EffectBindings<'_>>,
    ) -> Result<Scalar, ProviderError> {
        use TimeOp::*;
        let binding = || provider.expect("explicit clock provider");
        Ok(match (self, args) {
            (Nanoseconds, [Scalar::Int(n), ..]) => {
                Scalar::Duration(Duration::from_nanos(n.word_or_error()?))
            }
            (Milliseconds, [Scalar::Int(n), ..]) => {
                Scalar::Duration(Duration::from_millis(n.word_or_error()?)?)
            }
            (Seconds, [Scalar::Int(n), ..]) => {
                Scalar::Duration(Duration::from_seconds(n.word_or_error()?)?)
            }
            (AsNanoseconds, [Scalar::Duration(d), ..]) => Scalar::int(d.as_nanos()),
            (AddDuration, [Scalar::Duration(a), Scalar::Duration(b), _]) => {
                Scalar::Duration(a.checked_add(*b)?)
            }
            (SubtractDuration, [Scalar::Duration(a), Scalar::Duration(b), _]) => {
                Scalar::Duration(a.checked_sub(*b)?)
            }
            (After, [Scalar::Instant(now), Scalar::Duration(delay), _]) => {
                Scalar::Instant(now.checked_add(*delay)?)
            }
            (Since, [Scalar::Instant(later), Scalar::Instant(earlier), _]) => {
                Scalar::Duration(later.since(earlier)?)
            }
            (Reached, [Scalar::Instant(now), Scalar::Instant(deadline), _]) => {
                Scalar::Bool(now.reached(deadline)?)
            }
            (FromUnixNanoseconds, [Scalar::Int(n), ..]) => {
                Scalar::Timestamp(Timestamp::from_unix_nanos(n.word_or_error()?))
            }
            (UnixNanoseconds, [Scalar::Timestamp(stamp), ..]) => Scalar::int(stamp.unix_nanos()),
            (
                FormatTimestamp,
                [
                    Scalar::Timestamp(stamp),
                    Scalar::String(zone),
                    Scalar::String(rules),
                ],
            ) => Scalar::String(stamp.format(zone, rules)?.into()),
            (MonotonicNow, _) => Scalar::Instant(binding().monotonic_now()?),
            (WallNow, _) => Scalar::Timestamp(binding().wall_now()?),
            (Sleep, [Scalar::Duration(d), ..]) => {
                binding().sleep(*d)?;
                Scalar::Unit
            }
            (SleepUntil, [Scalar::Instant(deadline), ..]) => {
                binding().sleep_until(deadline)?;
                Scalar::Unit
            }
            _ => unreachable!("checked time operands"),
        })
    }
}
