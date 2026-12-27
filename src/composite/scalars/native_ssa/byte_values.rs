//! Admit operations between String and Bytes, and the elements and slices of
//! both, random keys, which are stored as Bytes, the text of a time, and the
//! F64 functions of `std.math`. A String counts characters and Bytes counts bytes.
use super::{sequence, *};
use crate::random::RandomError;
use crate::{
    FailureClass,
    composite::scalars::{ByteOp, JsonOp, RandomOp, Scalar, TextOp},
    modules::timestamp_text::REFUSALS,
    native_ssa::{HOLE, bytes::Helper, f64_math, text::Helper as TextHelper},
};

#[derive(Clone, Copy)]
pub(super) enum Operation {
    /// The bytes of a text, which the result borrows.
    Encode(FunctionId),
    /// The text that valid bytes hold, which the result borrows.
    Decode(FunctionId),
    DecodeChunk {
        callee: FunctionId,
        carry: usize,
        refused: SiteId,
    },
    /// The fragments with one more chunk, extended in place when nothing
    /// reads the old ones again.
    PushChunk {
        callee: FunctionId,
        chunk: usize,
        refused: SiteId,
    },
    /// The bytes of every chunk, which the result borrows.
    JoinChunks,
    /// A helper that reads every lane of its operands. It may make a text or a
    /// random key, which the allocator can refuse if there is a site.
    Read {
        callee: FunctionId,
        args: [Option<usize>; 2],
        refused: Option<SiteId>,
    },
    /// An Int that a key draws at an index in a range.
    Draw {
        callee: FunctionId,
        index: usize,
        bounds: usize,
        /// The helper numbers its failures from one, in this order. The last
        /// reports the index.
        failures: [SiteId; 3],
    },
    /// A text as an `Ok`, whose lane the result borrows.
    WrapOk,
    /// The key of a system seed.
    SeedKey {
        /// Says why there is none. Where the plan has no `systemSeed` there should
        /// be one, and an error stops the program as `Unavailable`.
        refused: Option<FunctionId>,
        /// The helper numbers its failures from one, in this order.
        failures: [SiteId; 2],
    },
    /// A function of the runtime for one or two F64. The last operand is the
    /// source of the step.
    Real {
        callee: FunctionId,
        first: Option<usize>,
        /// Of a result that is not finite. The function makes its message.
        failure: SiteId,
    },
    /// A helper that reads every lane of its operands and says why it has no
    /// result.
    Try {
        callee: FunctionId,
        args: [Option<usize>; 2],
        /// The helper numbers its failures from one, in this order.
        failures: [Option<SiteId>; 4],
    },
    Length,
    Index {
        callee: FunctionId,
        offset: usize,
        bounds: SiteId,
    },
    Slice {
        callee: FunctionId,
        range: [usize; 2],
        bounds: SiteId,
        /// Set for a String, whose helper also reports invalid UTF-8.
        invalid: Option<SiteId>,
    },
    /// The text of a successful decode, or the fallback.
    Or(usize),
    ErrorOffset(SiteId),
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation>, ExecutionFailure> {
    let site = |module: &mut Module, class, message: Option<&str>| {
        sequence::site(module, origin, class, step.op.name(), message)
    };
    if let ScalarOp::Host(HostOp::Time(TimeOp::FormatTimestamp), args) = step.op {
        let [first, second, third] = REFUSALS.map(|why| (FailureClass::Precondition, why));
        let refused = (FailureClass::HostAbort, sequence::REFUSED);
        let mut failures = [None; 4];
        let reasons = [refused, first, second, third];
        for (failure, (class, message)) in failures.iter_mut().zip(reasons) {
            *failure = Some(site(module, class, Some(message))?);
        }
        return Ok(Some(Operation::Try {
            callee: Helper::TimestampText
                .declare(module, contracts)
                .map_err(invalid_ssa)?,
            args,
            failures,
        }));
    }
    let ScalarOp::Text(op, args) = step.op else {
        return Ok(None);
    };
    let input = &plan.slots[step.src];
    let mut declare = |helper: Helper, module: &mut Module| {
        helper.declare(module, contracts).map_err(invalid_ssa)
    };
    Ok(Some(match (op, input, args) {
        (TextOp::Encode, Kind::String, _) => Operation::Encode(declare(Helper::Encode, module)?),
        (TextOp::Decode, Kind::Bytes, _) => Operation::Decode(declare(Helper::Decode, module)?),
        (TextOp::ByteStorage(ByteOp::DecodeChunk), Kind::Bytes, [Some(carry), None]) => {
            let class = FailureClass::HostAbort;
            Operation::DecodeChunk {
                callee: declare(Helper::DecodeChunk, module)?,
                carry,
                refused: site(module, class, Some(sequence::REFUSED))?,
            }
        }
        (TextOp::ByteStorage(ByteOp::PushChunk), _, [Some(chunk), None]) => {
            let class = FailureClass::HostAbort;
            Operation::PushChunk {
                callee: declare(Helper::Extend, module)?,
                chunk,
                refused: site(module, class, Some(sequence::REFUSED))?,
            }
        }
        (TextOp::ByteStorage(ByteOp::JoinChunks), ..) => Operation::JoinChunks,
        (TextOp::ByteStorage(ByteOp::Find), _, args) => Operation::Read {
            callee: declare(Helper::Find, module)?,
            args,
            refused: None,
        },
        (TextOp::DecodeLossy | TextOp::Sha256Hex, Kind::Bytes, args)
        | (TextOp::Random(RandomOp::SaveKey), Kind::RandomKey, args) => {
            let helper = match op {
                TextOp::Random(_) => Helper::SaveKey,
                TextOp::Sha256Hex => Helper::Sha256,
                _ => Helper::DecodeLossy,
            };
            let class = FailureClass::HostAbort;
            Operation::Read {
                callee: declare(helper, module)?,
                args,
                refused: Some(site(module, class, Some(sequence::REFUSED))?),
            }
        }
        (TextOp::Is, Kind::Rune, [Some(name), None]) => {
            // It is a constant wherever std.text names a property.
            let Some(ScalarOp::Constant(Scalar::String(name), _)) =
                name.checked_sub(1).map(|index| &plan.steps[index].op)
            else {
                return Ok(None);
            };
            let helper = match &**name {
                "letter" => Helper::IsLetter,
                "upper" => Helper::IsUpper,
                "lower" => Helper::IsLower,
                "space" => Helper::IsSpace,
                _ => return Ok(None),
            };
            Operation::Read {
                callee: declare(helper, module)?,
                args: [None; 2],
                refused: None,
            }
        }
        (TextOp::RealCall, Kind::Real, [Some(name), Some(first)]) => {
            // It is a constant wherever std.math names a function.
            let Some(ScalarOp::Constant(Scalar::String(name), _)) =
                name.checked_sub(1).map(|index| &plan.steps[index].op)
            else {
                return Ok(None);
            };
            let found = f64_math::declare(name, module, contracts).map_err(invalid_ssa)?;
            let Some((callee, operands)) = found else {
                return Ok(None);
            };
            Operation::Real {
                callee,
                first: (operands == 2).then_some(first),
                failure: site(module, step.op.failure_class(), None)?,
            }
        }
        (TextOp::Random(RandomOp::Derive), Kind::RandomKey, args @ [Some(label), None]) => {
            let helper = match plan.slots[label] {
                Kind::String => Helper::DeriveText,
                _ => Helper::DeriveInt,
            };
            let class = FailureClass::HostAbort;
            Operation::Read {
                callee: declare(helper, module)?,
                args,
                refused: Some(site(module, class, Some(sequence::REFUSED))?),
            }
        }
        (TextOp::Random(RandomOp::Int), Kind::RandomKey, [Some(index), Some(bounds)]) => {
            let mut failure = |message: &str| site(module, step.op.failure_class(), Some(message));
            let failures = [
                failure("random index must be nonnegative")?,
                failure("uniform-i64 needs lower < upper")?,
                failure(&format!("random retry limit exhausted at element {HOLE}"))?,
            ];
            Operation::Draw {
                callee: declare(Helper::RandomInt, module)?,
                index,
                bounds,
                failures,
            }
        }
        (TextOp::IoTextOk, Kind::String, _) => Operation::WrapOk,
        (TextOp::Random(op @ (RandomOp::Key | RandomOp::RestoreKey)), _, args) => {
            let (helper, message) = match op {
                RandomOp::Key => (Helper::RandomKey, "random seed must be nonnegative"),
                _ => (
                    Helper::RestoreKey,
                    "invalid or unsupported versioned random key JSON",
                ),
            };
            let class = step.op.failure_class();
            Operation::Try {
                callee: declare(helper, module)?,
                args,
                failures: [
                    Some(site(
                        module,
                        FailureClass::HostAbort,
                        Some(sequence::REFUSED),
                    )?),
                    Some(site(module, class, Some(message))?),
                    None,
                    None,
                ],
            }
        }
        (TextOp::Random(RandomOp::UnitReal), Kind::RandomKey, args) => {
            let class = step.op.failure_class();
            let negative = site(module, class, Some("random index must be nonnegative"))?;
            Operation::Try {
                callee: declare(Helper::RandomUnit, module)?,
                args,
                failures: [Some(negative), None, None, None],
            }
        }
        (TextOp::Random(RandomOp::SeedKey), ..) => {
            let seeds = |step: &Step| matches!(step.op, ScalarOp::Host(HostOp::SystemSeed, _));
            let mut failure = |error: RandomError| {
                site(module, step.op.failure_class(), Some(&error.to_string()))
            };
            let failures = [
                failure(RandomError::Denied)?,
                failure(RandomError::Unavailable)?,
            ];
            Operation::SeedKey {
                refused: (plan.steps.iter().any(seeds))
                    .then(|| super::effects::seed_refused(module, contracts))
                    .transpose()?,
                failures,
            }
        }
        (TextOp::Json(op), _, args) => {
            let (helper, refuses) = match op {
                JsonOp::Look => (Helper::JsonLook, false),
                JsonOp::Token => (Helper::JsonToken, true),
                JsonOp::Quote => (Helper::JsonQuote, false),
            };
            let class = FailureClass::HostAbort;
            Operation::Read {
                callee: declare(helper, module)?,
                args,
                refused: refuses
                    .then(|| site(module, class, Some(sequence::REFUSED)))
                    .transpose()?,
            }
        }
        (TextOp::Length, Kind::Bytes, _) => Operation::Length,
        (TextOp::Index, Kind::String | Kind::Bytes, [Some(offset), None]) => {
            let helper = if *input == Kind::String {
                Helper::Rune
            } else {
                Helper::Get
            };
            Operation::Index {
                callee: declare(helper, module)?,
                offset,
                bounds: site(module, FailureClass::Bounds, None)?,
            }
        }
        (TextOp::Slice, Kind::Bytes, [Some(start), Some(end)]) => Operation::Slice {
            callee: declare(Helper::Slice, module)?,
            range: [start, end],
            bounds: site(module, FailureClass::Bounds, None)?,
            invalid: None,
        },
        (TextOp::Slice, Kind::String, [Some(start), Some(end)]) => Operation::Slice {
            callee: TextHelper::Slice
                .declare(module, contracts)
                .map_err(invalid_ssa)?,
            range: [start, end],
            bounds: site(module, FailureClass::Bounds, None)?,
            invalid: Some(site(
                module,
                FailureClass::Precondition,
                Some("invalid UTF-8 runtime input"),
            )?),
        },
        (TextOp::GetOr, _, [Some(fallback), None]) => Operation::Or(fallback),
        (TextOp::ErrorOffset, ..) => Operation::ErrorOffset(site(
            module,
            step.op.failure_class(),
            Some("successful UTF-8 decode has no error offset"),
        )?),
        _ => return Ok(None),
    }))
}
