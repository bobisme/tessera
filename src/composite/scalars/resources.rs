use super::{Block, Evaluation, Exit, IoFailure, Kind, Plan, Scalar, Step};
use crate::modules::{EffectBindings, IoError, ProviderError, ScopedFile};
use crate::observe::coverage::ScalarEvent;
use crate::{ExecutionFailure, FailureClass};
use std::{ffi::OsStr, sync::Arc};

pub(super) fn with_file_kind(path: &Kind, body: &Kind) -> Result<Kind, String> {
    check_path(path, "withFile")?;
    match body {
        Kind::Result(ok, error) if matches!(error.as_ref(), Kind::IoError | Kind::Bottom) => {
            Ok(Kind::result(ok.as_ref().clone(), Kind::IoError))
        }
        _ => Err(format!(
            "withFile callback must return Result with IOError, got {body}"
        )),
    }
}

pub(super) fn check_path(path: &Kind, operation: &str) -> Result<(), String> {
    path.require_public(operation)?;
    if !matches!(path, Kind::String | Kind::Path) {
        return Err(format!("{operation} expects a String or Path, got {path}"));
    }
    Ok(())
}

pub(super) fn path_of(value: &Scalar) -> &OsStr {
    match value {
        Scalar::String(path) => OsStr::new(path.as_ref()),
        Scalar::Path(path) => path.as_ref(),
        _ => unreachable!("checked file path"),
    }
}

pub(super) fn read_kind(count: &Kind) -> Result<Kind, String> {
    count.require_public("readUpTo")?;
    if !count.integer() {
        return Err(format!("readUpTo expects an Int byte count, got {count}"));
    }
    Ok(Kind::result(Kind::Bytes, Kind::IoError))
}

pub(super) fn at(step: &Step, operation: &str, mut failure: ExecutionFailure) -> ExecutionFailure {
    failure.operation.get_or_insert_with(|| operation.into());
    failure.declaration = failure
        .declaration
        .or_else(|| step.origin.clone().map(Box::new));
    failure.call = failure.call.or_else(|| step.call.clone().map(Box::new));
    failure
}

pub(super) fn before_provider_step(
    step: &Step,
    provider: &mut EffectBindings<'_>,
) -> Result<(), ExecutionFailure> {
    provider.before_step().map_err(|mut failure| {
        failure.declaration = step.origin.clone().map(Box::new);
        failure.call = step.call.clone().map(Box::new);
        failure
    })
}

pub(super) fn modeled(step: &Step, operation: &str, error: IoError) -> ExecutionFailure {
    at(
        step,
        operation,
        ExecutionFailure::new(
            FailureClass::HostOperation,
            operation,
            format!("{operation}: {error}"),
        ),
    )
}

pub(super) fn locate_modeled(
    value: &mut Scalar,
    step: &Step,
    operation: &str,
    report_at_entry: bool,
) {
    if let Scalar::Result(Err(error)) = value
        && let Scalar::IoError(io) = Arc::make_mut(error)
    {
        io.diagnostic
            .get_or_insert_with(|| modeled(step, operation, io.error).into());
        io.report_at_entry |= report_at_entry;
    }
}

pub(super) fn attach_modeled_cleanup(
    value: &mut Scalar,
    step: &Step,
    operation: &str,
    failures: impl IntoIterator<Item = ExecutionFailure>,
) {
    locate_modeled(value, step, operation, true);
    let Scalar::Result(Err(error)) = value else {
        unreachable!("checked modeled error");
    };
    let Scalar::IoError(io) = Arc::make_mut(error) else {
        unreachable!("checked IO error");
    };
    let primary = Arc::make_mut(io.diagnostic.as_mut().expect("located modeled error"));
    for failure in failures {
        primary.push_cleanup(failure);
    }
}

pub(super) fn is_modeled_error(value: &Scalar) -> bool {
    matches!(value, Scalar::Result(Err(error)) if matches!(error.as_ref(), Scalar::IoError(_)))
}

pub(super) fn provider_error(
    step: &Step,
    operation: &str,
    error: ProviderError,
) -> Result<Scalar, Exit> {
    match error {
        ProviderError::Modeled(error) => Ok(Scalar::Result(Err(Scalar::IoError(IoFailure {
            error,
            diagnostic: Some(modeled(step, operation, error).into()),
            report_at_entry: true,
        })
        .into()))),
        ProviderError::Abort(failure) => Err(at(step, operation, failure).into()),
    }
}

pub(super) fn cleanup_failure(
    step: &Step,
    operation: &str,
    error: ProviderError,
) -> ExecutionFailure {
    match error {
        ProviderError::Modeled(error) => modeled(step, operation, error),
        ProviderError::Abort(failure) => at(step, operation, failure),
    }
}

fn add_cleanup(
    step: &Step,
    operation: &str,
    primary: Result<Scalar, Exit>,
    cleanup: Result<(), ProviderError>,
) -> Result<Scalar, Exit> {
    let Err(error) = cleanup else { return primary };
    if matches!(primary, Ok(Scalar::Result(Ok(_)))) {
        return provider_error(step, operation, error);
    }
    let secondary = match error {
        ProviderError::Modeled(error) => modeled(step, operation, error),
        ProviderError::Abort(failure) => at(step, operation, failure),
    };
    match primary {
        Err(Exit::Failure(mut failure)) => {
            failure.push_cleanup(secondary);
            Err(Exit::Failure(failure))
        }
        Err(Exit::Cancelled) => Err(Exit::Failure(secondary)),
        Ok(mut value @ Scalar::Result(Err(_))) => {
            let operation = if matches!(step.op, super::ScalarOp::WithFile { .. }) {
                "withFile.callback"
            } else {
                step.op.name()
            };
            attach_modeled_cleanup(&mut value, step, operation, [secondary]);
            Ok(value)
        }
        _ => unreachable!("checked withFile result"),
    }
}

pub(super) fn finish_file(
    step: &Step,
    [join_operation, release_operation]: [&str; 2],
    provider: &mut EffectBindings<'_>,
    mut file: Box<dyn ScopedFile>,
    result: Result<Scalar, Exit>,
) -> Result<Scalar, Exit> {
    let join = provider.file_operation(|| file.join_pending());
    let release = provider.file_operation(|| file.release());
    let result = add_cleanup(step, join_operation, result, join);
    add_cleanup(step, release_operation, result, release)
}

pub(super) fn eval_read(
    step: &Step,
    scope: usize,
    run: &mut Evaluation<'_, '_, '_>,
) -> Result<Scalar, Exit> {
    let Scalar::Int(count) = run.values[step.src] else {
        unreachable!("checked readUpTo count")
    };
    let limit = read_count(step, count)?;
    let provider = run.provider.as_deref_mut().expect("explicit provider");
    let file = run.files.get_mut(&scope).expect("active file scope");
    match provider.read_file(file.as_mut(), limit) {
        Ok(bytes) => Ok(Scalar::ok(Scalar::Bytes(bytes.into()))),
        Err(error) => provider_error(step, "readUpTo", error),
    }
}

pub(super) fn read_count(step: &Step, count: i64) -> Result<u64, ExecutionFailure> {
    u64::try_from(count).map_err(|_| {
        at(
            step,
            "readUpTo",
            ExecutionFailure::new(
                FailureClass::Precondition,
                "readUpTo",
                "readUpTo expects a nonnegative byte count",
            ),
        )
    })
}

impl Plan {
    pub(super) fn eval_file_scope<const RECORD: bool>(
        &self,
        step: &Step,
        scope: usize,
        body: &Block,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let path = path_of(&run.values[step.src]);
        let provider = run.provider.as_deref_mut().expect("explicit provider");
        let file = match provider.open_read(path) {
            Ok(file) => file,
            Err(error) => return provider_error(step, "withFile.acquire", error),
        };
        assert!(
            run.files.insert(scope, file).is_none(),
            "duplicate live file scope"
        );
        let result = self.eval_boundary::<RECORD>(body, run, record);
        let file = run.files.remove(&scope).expect("active file scope");
        let provider = run.provider.as_deref_mut().expect("explicit provider");
        finish_file(
            step,
            ["withFile.join", "withFile.release"],
            provider,
            file,
            result,
        )
    }
}
