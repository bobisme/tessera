use crate::shared::Arc;
use super::{
    FailureClass, IoError, IoFailure, NativeFailure, Scalar, Site,
    table_storage::{Key, Table},
};
use crate::modules::{Bindings, ReadOutput, ScopedFile};
use std::{
    ffi::{OsStr, OsString},
    sync::Mutex,
};

pub(super) fn modeled(result: Result<Scalar, IoError>, site: Site) -> Scalar {
    match result {
        Ok(value) => Scalar::ok(value),
        Err(error) => Scalar::Result(Err(Scalar::IoError(IoFailure {
            error,
            diagnostic: Some(host_failure(site, error).into()),
            report_at_entry: false,
        })
        .into())),
    }
}

pub(super) fn args(host: &mut Bindings<'_>, site: Site) -> Scalar {
    modeled(
        host.args().map(|args| {
            Scalar::Seq(
                args.into_iter()
                    .map(|arg| Scalar::NativeString(arg.into()))
                    .collect(),
            )
        }),
        site,
    )
}

fn path_of(value: &Scalar) -> &OsStr {
    match value {
        Scalar::String(path) => OsStr::new(path.as_ref()),
        Scalar::Path(path) => path,
        _ => unreachable!("checked file path"),
    }
}

pub(super) fn int(value: &Scalar) -> i64 {
    let Scalar::Int(value) = *value else {
        unreachable!("checked Int")
    };
    value
}

pub(super) fn text(value: &Scalar) -> &str {
    let Scalar::String(value) = value else {
        unreachable!("checked String")
    };
    value
}

pub(super) fn from_native(value: &Scalar) -> Scalar {
    let Scalar::NativeString(name) = value else {
        unreachable!("checked NativeString")
    };
    Scalar::Path(name.clone())
}

pub(super) fn decode(value: &Scalar, site: Site) -> Scalar {
    let Scalar::NativeString(name) = value else {
        unreachable!("checked NativeString")
    };
    let text = name.to_str().ok_or(IoError::InvalidText);
    modeled(text.map(|text| Scalar::String(text.into())), site)
}

pub(super) fn from_text(value: &Scalar) -> Scalar {
    Scalar::Path(OsStr::new(text(value)).into())
}

pub(super) fn print(host: &mut Bindings<'_>, value: &Scalar, site: Site) -> Scalar {
    modeled(host.print(text(value)).map(|()| Scalar::Unit), site)
}

fn host_failure(site: Site, error: IoError) -> NativeFailure {
    site.fail(
        FailureClass::HostOperation,
        format!("{}: {error}", site.operation),
    )
}

fn located_io(site: Site, error: IoError) -> Scalar {
    Scalar::Result(Err(Scalar::IoError(IoFailure {
        error,
        diagnostic: Some(host_failure(site, error).into()),
        report_at_entry: true,
    })
    .into()))
}

pub(super) fn with_file(
    host: &mut Bindings<'_>,
    path: &Scalar,
    site: Site,
    body: impl FnOnce(&mut Bindings<'_>, &mut dyn ScopedFile) -> Result<Scalar, NativeFailure>,
) -> Result<Scalar, NativeFailure> {
    let mut file = match host.open_read(path_of(path)) {
        Ok(file) => file,
        Err(error) => {
            return Ok(located_io(
                Site { operation: "withFile.acquire", ..site },
                error,
            ));
        }
    };
    let mut outcome = body(host, file.as_mut());
    for (operation, cleanup) in [
        ("withFile.join", file.join_pending()),
        ("withFile.release", file.release()),
    ] {
        let Err(error) = cleanup else { continue };
        let error = error.into();
        let cleanup_site = Site { operation, ..site };
        match &mut outcome {
            Err(primary) => primary.push_cleanup(host_failure(cleanup_site, error)),
            Ok(Scalar::Result(Err(primary))) => {
                let Scalar::IoError(io) = Arc::make_mut(primary) else {
                    unreachable!("checked withFile callback error");
                };
                let diagnostic = io.diagnostic.get_or_insert_with(|| {
                    let callback = Site { operation: "withFile.callback", ..site };
                    host_failure(callback, io.error).into()
                });
                Arc::make_mut(diagnostic).push_cleanup(host_failure(cleanup_site, error));
                io.report_at_entry = true;
            }
            Ok(value) => *value = located_io(cleanup_site, error),
        }
    }
    outcome
}

pub(super) fn read_up_to(
    file: &mut dyn ScopedFile,
    count: &Scalar,
    site: Site,
) -> Result<Scalar, NativeFailure> {
    let count = u64::try_from(int(count)).map_err(|_| {
        site.fail(
            FailureClass::Precondition,
            "readUpTo expects a nonnegative byte count",
        )
    })?;
    Ok(match file.read_up_to(count) {
        Ok(bytes) => Scalar::ok(Scalar::Bytes(bytes.into())),
        Err(error) => located_io(site, error.into()),
    })
}

pub(super) fn print_or_fail(
    host: &mut Bindings<'_>,
    value: &Scalar,
    site: Site,
) -> Result<Scalar, NativeFailure> {
    host.print(text(value))
        .map(|()| Scalar::Unit)
        .map_err(|error| host_failure(site, error))
}

pub(super) fn read(
    host: &mut Bindings<'_>,
    path: &Scalar,
    limit: Option<&Scalar>,
    text: bool,
    returns_result: bool,
    site: Site,
) -> Result<Scalar, NativeFailure> {
    let result = host
        .read(
            path_of(path),
            limit.map_or(crate::modules::DEFAULT_READ_LIMIT as i64, int),
            text,
        )
        .map(|value| match value {
            ReadOutput::Bytes(bytes) => Scalar::Bytes(bytes.into()),
            ReadOutput::Text(text) => Scalar::String(text.into()),
        });
    if returns_result {
        Ok(modeled(result, site))
    } else {
        result.map_err(|error| host_failure(site, error))
    }
}

pub(super) fn replace(
    host: &mut Bindings<'_>,
    path: &Scalar,
    value: &Scalar,
    site: Site,
) -> Scalar {
    let Scalar::Bytes(bytes) = value else {
        unreachable!("checked Bytes")
    };
    modeled(
        host.replace(path_of(path), bytes).map(|()| Scalar::Unit),
        site,
    )
}

pub(super) fn entry_error(error: &Scalar, site: Site, error_set: bool) -> NativeFailure {
    let message = || format!("entry returned Err({error})");
    if let Scalar::IoError(io) = error {
        if io.report_at_entry {
            return io
                .diagnostic
                .as_deref()
                .expect("located IO failure")
                .clone();
        }
        return site.fail(FailureClass::HostOperation, message());
    }
    let failure = site.fail(FailureClass::ReturnedError, message());
    if error_set && let Scalar::Variant(_, _, fields) = error {
        let mut origins = fields.iter().filter_map(|field| match field {
            Scalar::IoError(io) => io.diagnostic.as_deref(),
            _ => None,
        });
        if let (Some(origin), None) = (origins.next(), origins.next()) {
            return failure.with_related_io(origin);
        }
    }
    failure
}

struct FileSource {
    path: OsString,
    count: u64,
    site: Site,
}

// A cloned slot can refer to the same affine value, but only one consumer
// can take its continuation. The producer itself owns no open descriptor.
#[derive(Clone)]
pub(crate) struct Stream(Arc<Mutex<Option<FileSource>>>);

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stream")
    }
}

impl PartialEq for Stream {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Stream {
    fn take(value: &Scalar, site: Site) -> Result<FileSource, NativeFailure> {
        let Scalar::Stream(stream) = value else {
            unreachable!("checked Stream")
        };
        stream
            .0
            .lock()
            .expect("stream lock")
            .take()
            .ok_or_else(|| site.fail(FailureClass::Precondition, "stream was already consumed"))
    }
}

pub(super) fn file(path: &Scalar, count: &Scalar, site: Site) -> Result<Scalar, NativeFailure> {
    let count = u64::try_from(int(count))
        .ok()
        .filter(|count| *count > 0)
        .ok_or_else(|| {
            site.fail(
                FailureClass::Precondition,
                "streamFile needs a positive chunk size",
            )
        })?;
    Ok(Scalar::Stream(Stream(Arc::new(Mutex::new(Some(
        FileSource {
            path: path_of(path).to_owned(),
            count,
            site,
        },
    ))))))
}

pub(super) fn cancel(value: &Scalar, site: Site) -> Result<Scalar, NativeFailure> {
    Stream::take(value, site)?;
    Ok(Scalar::Unit)
}

struct Issue {
    error: IoError,
    diagnostic: NativeFailure,
}

impl Issue {
    fn new(site: Site, operation: &'static str, error: IoError) -> Self {
        Self {
            error,
            diagnostic: host_failure(Site { operation, ..site }, error),
        }
    }
}

fn consume(
    host: &mut Bindings<'_>,
    source: FileSource,
    run: impl FnOnce(&mut dyn FnMut() -> Result<Option<Vec<u8>>, Issue>) -> Result<Scalar, Issue>,
) -> Scalar {
    let mut file: Option<Box<dyn ScopedFile>> = None;
    let mut outcome = run(&mut || {
        let file = match &mut file {
            Some(file) => file,
            slot @ None => slot.insert(
                host.open_read(&source.path)
                    .map_err(|error| Issue::new(source.site, "streamFile.acquire", error))?,
            ),
        };
        let chunk = file
            .read_up_to(source.count)
            .map_err(|error| Issue::new(source.site, "streamFile.read", error.into()))?;
        Ok((!chunk.is_empty()).then_some(chunk))
    });
    if let Some(mut file) = file {
        for (operation, cleanup) in [
            ("streamFile.join", file.join_pending()),
            ("streamFile.release", file.release()),
        ] {
            if let Err(error) = cleanup {
                let failure = Issue::new(source.site, operation, error.into());
                match &mut outcome {
                    Err(primary) => primary.diagnostic.push_cleanup(failure.diagnostic),
                    Ok(_) => outcome = Err(failure),
                }
            }
        }
    }
    match outcome {
        Ok(value) => Scalar::ok(value),
        Err(Issue { error, diagnostic }) => Scalar::Result(Err(Scalar::IoError(IoFailure {
            error,
            diagnostic: Some(diagnostic.into()),
            report_at_entry: true,
        })
        .into())),
    }
}

pub(super) fn take(
    host: &mut Bindings<'_>,
    value: &Scalar,
    bound: &Scalar,
    site: Site,
) -> Result<Scalar, NativeFailure> {
    let bound = usize::try_from(int(bound)).map_err(|_| {
        site.fail(
            FailureClass::Precondition,
            "takeUpTo needs a nonnegative bound in range",
        )
    })?;
    Ok(consume(host, Stream::take(value, site)?, |pull| {
        let mut items = Vec::new();
        for _ in 0..bound {
            let Some(chunk) = pull()? else { break };
            items.push(Scalar::Bytes(chunk.into()));
        }
        Ok(Scalar::Seq(items.into()))
    }))
}
