//! `assertNear` and `expectFailure` for tests that the interpreter runs.
use super::value_ops::linear_items;
use super::*;
use crate::Value;
use std::ops::RangeInclusive;

pub(super) fn near_kind(actual: &Kind, expected: &Kind) -> Result<(), String> {
    let list = |kind: &Kind| kind.linear_element().is_some_and(Kind::numeric);
    if actual.numeric() && expected.numeric() || list(actual) && list(expected) {
        return Ok(());
    }
    Err(format!(
        "assertNear compares two numbers or two lists of numbers, got {actual} and {expected}"
    ))
}

fn number(value: &Scalar) -> Result<Value, String> {
    Ok(match value {
        Scalar::Int(n) => Value::Int(n.word_or_error()?),
        Scalar::Real(n) => Value::Real(*n),
        Scalar::F32(n) => Value::Real(f64::from(*n)),
        _ => unreachable!("checked number"),
    })
}

fn numbers(value: &Scalar) -> Result<Value, String> {
    match value {
        Scalar::Seq(_) | Scalar::Dense { .. } => {
            let items: Result<_, _> = linear_items(value).iter().map(number).collect();
            items.map(Value::Tuple)
        }
        value => number(value),
    }
}

fn length(value: &Scalar) -> Option<usize> {
    match value {
        Scalar::Seq(_) | Scalar::Dense { .. } => Some(linear_items(value).len()),
        _ => None,
    }
}

pub(super) fn near(
    actual: &Scalar,
    expected: &Scalar,
    absolute: f64,
    relative: f64,
) -> Result<Scalar, String> {
    if let (Some(a), Some(b)) = (length(actual), length(expected))
        && a != b
    {
        return Err(format!("lists have {a} and {b} items"));
    }
    crate::testing::near(&numbers(actual)?, &numbers(expected)?, absolute, relative)
        .map(|()| Scalar::Unit)
}

/// Pass if the body failed as expected. The inner result fails the test; the
/// outer one keeps anything that is not a checked failure, such as a pause.
pub(super) fn expected_failure(
    class: FailureClass,
    origin: Option<&RangeInclusive<usize>>,
    outcome: Result<(), Exit>,
) -> Result<Result<Scalar, String>, Exit> {
    let failure = match outcome {
        Ok(()) => {
            return Ok(Err(format!(
                "expected {class:?}, but the expression returned"
            )));
        }
        // Running out of work says nothing about the code under test.
        Err(Exit::Failure(failure)) if failure.class != FailureClass::ResourceLimit => failure,
        Err(exit) => return Err(exit),
    };
    if failure.class != class {
        return Ok(Err(format!(
            "expected {class:?}, got {:?}: {}",
            failure.class, failure.message
        )));
    }
    let elsewhere = origin.is_some_and(|lines| {
        failure
            .declaration
            .as_ref()
            .is_none_or(|span| !lines.contains(&span.line))
    });
    if elsewhere {
        return Ok(Err(format!(
            "{class:?} came from a different declaration: {}",
            failure.message
        )));
    }
    Ok(Ok(Scalar::Unit))
}
