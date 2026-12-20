use super::{Block, Evaluation, Exit, IoFailure, Kind, Plan, Scalar, Step};
use crate::modules::{IoError, ProviderError};
use crate::observe::coverage::ScalarEvent;
use crate::{ExecutionFailure, FailureClass};
use std::{ffi::OsStr, sync::Arc};

pub(super) fn with_file_kind(path: &Kind, body: &Kind) -> Result<Kind, String> {
    path.require_public("withFile")?;
    if !matches!(path, Kind::String | Kind::Path) {
        return Err(format!("withFile expects a String or Path, got {path}"));
    }
    match body {
        Kind::Result(ok, error) if matches!(error.as_ref(), Kind::IoError | Kind::Bottom) => {
            Ok(Kind::result(ok.as_ref().clone(), Kind::IoError))
        }
        _ => Err(format!(
            "withFile callback must return Result with IOError, got {body}"
        )),
    }
}

pub(super) fn read_kind(count: &Kind) -> Result<Kind, String> {
    count.require_public("readUpTo")?;
    if !count.integer() {
        return Err(format!("readUpTo expects an Int byte count, got {count}"));
    }
    Ok(Kind::result(Kind::Bytes, Kind::IoError))
}

fn at(step: &Step, operation: &str, mut failure: ExecutionFailure) -> ExecutionFailure {
    failure.operation.get_or_insert_with(|| operation.into());
    failure.declaration = failure
        .declaration
        .or_else(|| step.origin.clone().map(Box::new));
    failure.call = failure.call.or_else(|| step.call.clone().map(Box::new));
    failure
}

fn modeled(step: &Step, operation: &str, error: IoError) -> ExecutionFailure {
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

pub(super) fn locate_modeled(value: &mut Scalar, step: &Step, operation: &str) {
    if let Scalar::Result(Err(error)) = value
        && let Scalar::IoError(io) = Arc::make_mut(error)
        && io.diagnostic.is_none()
    {
        io.diagnostic = Some(modeled(step, operation, io.error).into());
    }
}

fn provider_error(step: &Step, operation: &str, error: ProviderError) -> Result<Scalar, Exit> {
    match error {
        ProviderError::Modeled(error) => Ok(Scalar::Result(Err(Scalar::IoError(IoFailure {
            error,
            diagnostic: Some(modeled(step, operation, error).into()),
        })
        .into()))),
        ProviderError::Abort(failure) => Err(at(step, operation, failure).into()),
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
        Ok(mut value @ Scalar::Result(Err(_))) => {
            locate_modeled(&mut value, step, "withFile.callback");
            let Scalar::Result(Err(error)) = &mut value else {
                unreachable!()
            };
            let Scalar::IoError(io) = Arc::make_mut(error) else {
                unreachable!("checked withFile error")
            };
            Arc::make_mut(io.diagnostic.as_mut().expect("located modeled error"))
                .push_cleanup(secondary);
            Ok(value)
        }
        _ => unreachable!("checked withFile result"),
    }
}

pub(super) fn eval_read(
    step: &Step,
    scope: usize,
    run: &mut Evaluation<'_, '_, '_>,
) -> Result<Scalar, Exit> {
    let Scalar::Int(count) = run.values[step.src] else {
        unreachable!("checked readUpTo count")
    };
    let limit = u64::try_from(count).map_err(|_| {
        at(
            step,
            "readUpTo",
            ExecutionFailure::new(
                FailureClass::Precondition,
                "readUpTo",
                "readUpTo expects a nonnegative byte count",
            ),
        )
    })?;
    let provider = run.provider.as_deref_mut().expect("explicit provider");
    let file = run.files.get_mut(&scope).expect("active file scope");
    match provider.file_operation(|| file.read_up_to(limit)) {
        Ok(bytes) => Ok(Scalar::ok(Scalar::Bytes(bytes.into()))),
        Err(error) => provider_error(step, "readUpTo", error),
    }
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
        let path = match &run.values[step.src] {
            Scalar::String(path) => OsStr::new(path.as_ref()),
            Scalar::Path(path) => path.as_ref(),
            _ => unreachable!("checked withFile path"),
        };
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
        let mut file = run.files.remove(&scope).expect("active file scope");
        let provider = run.provider.as_deref_mut().expect("explicit provider");
        let join = provider.file_operation(|| file.join_pending());
        let release = provider.file_operation(|| file.release());
        let result = add_cleanup(step, "withFile.join", result, join);
        add_cleanup(step, "withFile.release", result, release)
    }
}
