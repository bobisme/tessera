use super::*;
use crate::composite::scalars::{
    Exit, IoError, host_value, resources,
    streams::{Stream, StreamOp},
};
use crate::modules::ScopedFile;
use crate::native_ssa::FAILURE_WORDS;
use crate::{FailureClass, products::render_outputs};
use std::{
    ffi::{OsStr, c_void},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use super::{
    bytes_layout,
    io_errors::{LIMIT, Words, full, place},
    wire as bridge,
};

type Entry = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

pub(crate) struct Invocation<'a> {
    pub(super) ordered: &'a OrderedPlan<'a>,
    pub(super) source: &'a Plan,
    pub(super) module: Verified<'a>,
    pub(super) entry: FunctionId,
}

impl Invocation<'_> {
    /// Execute exactly one matching emitted entry. `entry` must implement
    /// this verified signature and link the approved synchronous shims.
    #[allow(dead_code)]
    pub(crate) unsafe fn run_entry(
        &self,
        raw: &str,
        bindings: &mut EffectBindings<'_>,
        entry: Entry,
    ) -> Result<(String, Vec<String>), ExecutionFailure> {
        self.ordered.with_bindings(bindings, |provider| {
            if provider.schedules_tasks() {
                return Err(unsupported(
                    "entry",
                    "native effects do not support task scheduling",
                ));
            }
            let source = self.source;
            source.check_flow(provider, false)?;
            let (inputs, output_kinds) = source.read_inputs(raw, "")?;
            let mut run = Run {
                source,
                provider,
                scopes: vec![],
                errors: vec![],
                words: Words::new(limit()),
                values: vec![],
                failure: None,
            };
            let mut args = Vec::new();
            for input in &inputs {
                match input {
                    Scalar::Int(i) => args.push(i.word_or_error()? as u64),
                    Scalar::Bool(b) => args.push(u64::from(*b)),
                    Scalar::Real(x) => args.push(x.to_bits()),
                    Scalar::F32(x) => args.push(x.to_bits().into()),
                    Scalar::String(s) => args.extend(text_words(s)),
                    Scalar::Bytes(bytes) => args.extend(byte_words(bytes)),
                    _ => return Err(protocol("unsupported admitted input")),
                }
            }
            let mut context = bridge::Context {
                state: (&mut run as *mut Run<'_, '_, '_>).cast(),
                dispatch,
            };
            args.push((&mut context as *mut bridge::Context) as u64);
            let results = &self.module.functions[self.entry.0].signature.results;
            let result_count = results
                .iter()
                .map(|ty| if matches!(ty, Type::Buffer(_)) { 2 } else { 1 })
                .sum();
            let mut words = vec![0; result_count];
            let mut failure = [0; FAILURE_WORDS];
            let status = unsafe { entry(args.as_ptr(), words.as_mut_ptr(), failure.as_mut_ptr()) };
            match status {
                0 if run.failure.is_none() && run.scopes.is_empty() => (),
                1 => {
                    let site = SiteId(failure[0] as usize);
                    let exact = match run.failure.take() {
                        Some((index, failure))
                            if self
                                .module
                                .failure_sites
                                .get(site.0)
                                .and_then(|site| site.origin)
                                .and_then(|origin| self.module.origins[origin.0].graph_slot)
                                == Some(index + 1) =>
                        {
                            failure
                        }
                        Some(_) => protocol("host diagnostic does not match the returned site"),
                        None => self
                            .module
                            .static_failure(site)
                            .unwrap_or_else(|| protocol("missing native failure diagnostic")),
                    };
                    return Err(run.unwind(exact));
                }
                _ => return Err(run.unwind(protocol("invalid native effect exit"))),
            }
            let mut decoded = vec![Scalar::Unit; source.slots.len()];
            let mut at = 0;
            for ((_, slot), kind) in source.outputs.iter().zip(output_kinds.iter()) {
                decoded[*slot] = decode(kind, &words, &mut at, &run)?;
            }
            if at != words.len() {
                return Err(protocol("unexpected native result width"));
            }
            source.check_outputs(&decoded, &output_kinds)?;
            source.check_entry_result(&decoded)?;
            Ok((
                render_outputs(
                    &source.outputs,
                    source.structured.then_some(&source.result_layout),
                    |slot| decoded[*slot].to_string(),
                ),
                source.lints().to_vec(),
            ))
        })
    }
}

fn text_words(s: &str) -> [u64; 2] {
    byte_words(s.as_bytes())
}

/// Empty loans have a zero address, as owners do.
fn byte_words(bytes: &[u8]) -> [u64; 2] {
    if bytes.is_empty() {
        [0, 0]
    } else {
        [bytes.as_ptr() as u64, bytes.len() as u64]
    }
}

/// Allocate an owner of a text or raw bytes for the program to release.
fn own_bytes(bytes: &[u8]) -> [u64; 2] {
    if bytes.is_empty() {
        return [0, 0];
    }
    let layout = bytes_layout::layout(bytes.len()).expect("owned byte length");
    let copy = unsafe { std::alloc::alloc(layout) };
    if copy.is_null() {
        std::alloc::handle_alloc_error(layout);
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), copy, bytes.len()) };
    [copy as u64, bytes.len() as u64]
}

/// Take a result owner that the runtime allocated.
fn take_bytes([address, len]: [u64; 2]) -> Vec<u8> {
    if len == 0 {
        return Vec::new();
    }
    let bytes = address as *mut u8;
    let copy = unsafe { std::slice::from_raw_parts(bytes, len as usize) }.to_vec();
    let layout = bytes_layout::layout(len as usize).expect("owned byte length");
    unsafe { std::alloc::dealloc(bytes, layout) };
    copy
}

/// The words before the rows of a block (`rows_v1.rs`), and the layout of one
/// lane of bytes.
const HEADER: usize = 6;
static CHUNKS: [u8; 10] = [1, 0, 2, 0, 10, 0, 0, 0, 0, 0];

fn words(count: usize) -> std::alloc::Layout {
    std::alloc::Layout::array::<u64>(count).expect("rows of a test host")
}

/// Allocate a `Seq Bytes` for the program to release.
fn own_chunks(chunks: &[Vec<u8>]) -> [u64; 2] {
    if chunks.is_empty() {
        return [0, 0];
    }
    let bytes = chunks.concat();
    let arena_words = bytes.len().div_ceil(8);
    unsafe {
        let arena = if arena_words == 0 {
            std::ptr::null_mut()
        } else {
            std::alloc::alloc(words(arena_words))
        };
        let block = std::alloc::alloc(words(HEADER + chunks.len() * 2)).cast::<u64>();
        assert!(!block.is_null() && (arena_words == 0 || !arena.is_null()));
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), arena, bytes.len());
        block.cast::<[u64; HEADER]>().write([
            CHUNKS.as_ptr() as u64,
            arena as u64,
            bytes.len() as u64,
            arena_words as u64 * 8,
            chunks.len() as u64,
            0,
        ]);
        let mut start = 0;
        for (row, chunk) in chunks.iter().enumerate() {
            let cell = block.add(HEADER + row * 2).cast::<[u64; 2]>();
            cell.write([start, chunk.len() as u64]);
            start += chunk.len() as u64;
        }
        [block as u64, chunks.len() as u64]
    }
}

/// Take a `Seq Bytes` that the runtime allocated.
fn take_chunks([address, count]: [u64; 2]) -> Vec<Vec<u8>> {
    if count == 0 {
        return Vec::new();
    }
    let block = address as *mut u64;
    unsafe {
        let [schema, arena, _, bytes, capacity, _] = block.cast::<[u64; HEADER]>().read();
        let rows = std::slice::from_raw_parts(block.add(HEADER).cast::<[u64; 2]>(), count as usize);
        let chunk = |&[start, len]: &[u64; 2]| match len {
            0 => Vec::new(),
            len => std::slice::from_raw_parts((arena + start) as *const u8, len as usize).to_vec(),
        };
        let chunks = rows.iter().map(chunk).collect();
        // A small arena lies in the block, behind the rows.
        let room = (schema >> 48 & 0xfff) as usize;
        let layout = words(HEADER + capacity as usize * 2 + room);
        let inside = arena.wrapping_sub(address) < layout.size() as u64;
        if bytes != 0 && !inside {
            let arena_layout = std::alloc::Layout::from_size_align(bytes as usize, 8);
            std::alloc::dealloc(arena as *mut u8, arena_layout.expect("a live arena"));
        }
        std::alloc::dealloc(block.cast(), layout);
        chunks
    }
}

struct Scope {
    slot: usize,
    step: usize,
    file: Box<dyn ScopedFile>,
}

struct Run<'plan, 'run, 'grants> {
    source: &'plan Plan,
    provider: &'run mut EffectBindings<'grants>,
    scopes: Vec<Scope>,
    errors: Vec<Arc<Scalar>>,
    words: Words<IoError>,
    values: Vec<Scalar>,
    failure: Option<(usize, ExecutionFailure)>,
}

unsafe extern "C" fn dispatch(state: *mut c_void, transport: u64, args: *const u64, out: *mut u64) {
    // The corresponding word frame is owned by `Invocation::run_entry`.
    let run = unsafe { &mut *state.cast::<Run<'_, '_, '_>>() };
    let index = unsafe { args.read() } as usize;
    if transport == bridge::ERROR_TEXT {
        let error = io_error(&run.errors, unsafe { args.add(1).read() });
        let words = match error {
            Ok(error) => {
                let [address, len] = own_bytes(error.to_string().as_bytes());
                [0, 0, address, len]
            }
            Err(_) => [2, 0, 0, 0],
        };
        unsafe { out.cast::<[u64; 4]>().write(words) };
        return;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| unsafe {
        run.dispatch(transport, index, args.add(1))
    }))
    .unwrap_or_else(|_| Err(protocol("effect provider panicked").into()));
    if bridge::returns_value(transport) {
        // The empty owner of a failed call.
        unsafe { out.add(2).cast::<[u64; 2]>().write([0, 0]) };
    }
    let payload = |run: &mut Run<'_, '_, '_>, value: &Scalar| match value {
        Scalar::Bytes(bytes) if transport == bridge::BYTES => {
            unsafe { out.add(2).cast::<[u64; 2]>().write(own_bytes(bytes)) };
            [0, 0]
        }
        Scalar::Seq(chunks) if transport == bridge::CHUNKS => {
            let bytes = |chunk: &Scalar| match chunk {
                Scalar::Bytes(bytes) => bytes.to_vec(),
                _ => unreachable!("a stream of bytes"),
            };
            let chunks: Vec<_> = chunks.iter().map(bytes).collect();
            unsafe { out.add(2).cast::<[u64; 2]>().write(own_chunks(&chunks)) };
            [0, 0]
        }
        value => run.payload(index, value),
    };
    let words = match outcome {
        Ok(Scalar::Result(Err(error))) => match run.word(error) {
            Ok(word) => [1, word],
            Err(failure) => {
                run.failure = Some((index, failure));
                [2, 0]
            }
        },
        Ok(Scalar::Result(Ok(value))) => payload(run, value.as_ref()),
        Ok(value) => payload(run, &value),
        Err(Exit::Failure(failure)) => {
            run.failure = Some((index, failure));
            [2, 0]
        }
        _ => {
            run.failure = Some((index, protocol("unexpected scoped effect exit")));
            [2, 0]
        }
    };
    unsafe { out.cast::<[u64; 2]>().write(words) };
}

/// The most failures that a run keeps. A test lowers it.
fn limit() -> u64 {
    #[cfg(test)]
    return LOWERED.get();
    #[cfg(not(test))]
    LIMIT
}

#[cfg(test)]
thread_local! {
    pub(super) static LOWERED: std::cell::Cell<u64> = const { std::cell::Cell::new(LIMIT) };
}

impl Run<'_, '_, '_> {
    /// Keep a failure and return its word.
    fn word(&mut self, error: Arc<Scalar>) -> Result<u64, ExecutionFailure> {
        let Scalar::IoError(failure) = &*error else {
            return Err(protocol("expected a native I/O error"));
        };
        let Some(word) = self.words.add(failure.error) else {
            let class = FailureClass::ResourceLimit;
            return Err(ExecutionFailure::new(
                class,
                "native effects",
                full(limit()),
            ));
        };
        self.errors.push(error);
        Ok(word)
    }

    fn remember(&mut self, value: Scalar) -> u64 {
        self.values.push(value);
        self.values.len() as u64
    }

    fn value(&self, id: u64) -> Result<&Scalar, ExecutionFailure> {
        id.checked_sub(1)
            .and_then(|id| self.values.get(id as usize))
            .ok_or_else(|| protocol("invalid native value reference"))
    }

    fn stream(&self, id: u64) -> Result<Stream, ExecutionFailure> {
        match self.value(id)? {
            Scalar::Stream(stream) => Ok(stream.clone()),
            _ => Err(protocol("expected a native file stream")),
        }
    }

    fn payload(&mut self, index: usize, value: &Scalar) -> [u64; 2] {
        match value {
            Scalar::Stream(_) => [0, self.remember(value.clone())],
            Scalar::Int(value) if let Ok(value) = value.word_or_error() => [0, value as u64],
            Scalar::Unit => [0, 0],
            _ => {
                self.failure = Some((index, protocol("unexpected native effect payload")));
                [2, 0]
            }
        }
    }

    /// Each selector comes from one typed site in the verified module.
    unsafe fn dispatch(
        &mut self,
        transport: u64,
        index: usize,
        args: *const u64,
    ) -> Result<Scalar, Exit> {
        let step = self
            .source
            .steps
            .get(index)
            .ok_or_else(|| protocol("unknown native effect site"))?;
        if transport == bridge::CONTROL && unsafe { args.read() } == bridge::STEP {
            resources::before_provider_step(step, self.provider)?;
            return Ok(Scalar::Unit);
        }
        match (&step.op, transport) {
            (
                ScalarOp::Host(
                    op @ (HostOp::Print
                    | HostOp::TryPrint
                    | HostOp::PrintOrFail
                    | HostOp::PrintError),
                    _,
                ),
                bridge::TEXT,
            ) => {
                let text = unsafe { read_text(args) }?;
                self.provider.replay_site(index);
                let result = if matches!(op, HostOp::PrintError) {
                    self.provider.print_error(text)
                } else {
                    self.provider.print(text)
                };
                self.host(step, *op, result, |()| Scalar::Unit)
            }
            (
                ScalarOp::Host(op @ (HostOp::WriteText | HostOp::TryWriteText), _),
                bridge::TWO_TEXTS,
            ) => {
                let path = unsafe { read_text(args) }?;
                let text = unsafe { read_text(args.add(2)) }?;
                self.provider.replay_site(index);
                let result = self.provider.write_text(OsStr::new(path), text);
                self.host(step, *op, result, |()| Scalar::Unit)
            }
            (ScalarOp::Host(HostOp::ReplaceFileAtomic, _), bridge::TEXT_BYTES) => {
                let path = unsafe { read_text(args) }?;
                let bytes = unsafe { read_bytes(args.add(2)) }?;
                self.provider.replay_site(index);
                let outcome = self.provider.replace_file_atomic(OsStr::new(path), bytes);
                self.host(step, HostOp::ReplaceFileAtomic, outcome, |()| Scalar::Unit)
            }
            (ScalarOp::Host(op @ (HostOp::ReadBytes | HostOp::TryReadBytes), _), bridge::BYTES) => {
                let path = unsafe { read_text(args) }?;
                let limit = unsafe { args.add(2).read() } as i64;
                self.provider.replay_site(index);
                let outcome = self
                    .provider
                    .read_bounded(Some(OsStr::new(path)), limit, false);
                self.host(step, *op, outcome, |value| match value {
                    crate::modules::ReadOutput::Bytes(bytes) => Scalar::Bytes(bytes.into()),
                    crate::modules::ReadOutput::Text(text) => Scalar::String(text.into()),
                })
            }
            (ScalarOp::WithFile { scope, .. }, bridge::TEXT) => {
                let path = unsafe { read_text(args) }?;
                if self.scopes.iter().any(|live| live.slot == *scope) {
                    return Err(protocol("native file scope already acquired").into());
                }
                match self.provider.open_read(OsStr::new(path)) {
                    Ok(file) => {
                        self.scopes.push(Scope {
                            slot: *scope,
                            step: index,
                            file,
                        });
                        Ok(Scalar::Unit)
                    }
                    Err(error) => resources::provider_error(step, "withFile.acquire", error),
                }
            }
            (ScalarOp::WithFile { scope, .. }, bridge::CONTROL) => {
                let [phase, tag, id] = unsafe { args.cast::<[u64; 3]>().read() };
                if phase != 1
                    || self.scopes.last().map(|live| (live.slot, live.step))
                        != Some((*scope, index))
                {
                    return Err(protocol("native file scope is not the current scope").into());
                }
                let incoming = match tag {
                    0 => Scalar::ok(Scalar::Unit),
                    1 => Scalar::Result(Err(io_error(&self.errors, id)?)),
                    _ => return Err(protocol("invalid scoped Result tag").into()),
                };
                let live = self.scopes.pop().expect("checked file scope");
                self.finish(live, Ok(incoming))
            }
            (ScalarOp::ReadUpTo { scope }, bridge::BYTES) => {
                let count = unsafe { args.add(2).read() };
                let count = resources::read_count(step, count as i64)?;
                let file = self
                    .scopes
                    .iter_mut()
                    .rev()
                    .find(|live| live.slot == *scope)
                    .ok_or_else(|| protocol("native read outside its file scope"))?;
                match self.provider.read_file(file.file.as_mut(), count) {
                    Ok(bytes) => Ok(Scalar::ok(Scalar::Bytes(bytes.into()))),
                    Err(error) => resources::provider_error(step, "readUpTo", error),
                }
            }
            (ScalarOp::Stream(StreamOp::File { .. }), bridge::TEXT_WORD) => {
                let path = unsafe { read_text(args) }?;
                let count = unsafe { args.add(2).read() } as i64;
                Ok(Scalar::Stream(Stream::file(
                    step,
                    index,
                    Scalar::String(path.into()),
                    count,
                )?))
            }
            (ScalarOp::Stream(StreamOp::Take(_)), bridge::CHUNKS) => {
                let [id, bound] = unsafe { args.cast::<[u64; 2]>().read() };
                self.stream(id)?
                    .take_file(self.source, step, bound as i64, self.provider)
            }
            (ScalarOp::Stream(StreamOp::Cancel), bridge::CONTROL) => {
                self.stream(unsafe { args.add(1).read() })?.cancel(step)
            }
            _ => Err(protocol("native effect selector does not match its typed site").into()),
        }
    }

    fn host<T>(
        &self,
        step: &Step,
        op: HostOp,
        result: Result<T, crate::modules::ProviderError>,
        bare: impl FnOnce(T) -> Scalar,
    ) -> Result<Scalar, Exit> {
        let mut scalar = host_value(op, result, bare).map_err(|mut failure| {
            failure.operation.get_or_insert_with(|| op.name().into());
            failure.declaration = step.origin.clone().map(Box::new);
            failure.call = step.call.clone().map(Box::new);
            failure
        })?;
        resources::locate_modeled(&mut scalar, step, op.name(), !self.scopes.is_empty());
        Ok(scalar)
    }

    fn finish(&mut self, live: Scope, outcome: Result<Scalar, Exit>) -> Result<Scalar, Exit> {
        resources::finish_file(
            &self.source.steps[live.step],
            ["withFile.join", "withFile.release"],
            self.provider,
            live.file,
            outcome,
        )
    }

    fn unwind(&mut self, mut primary: ExecutionFailure) -> ExecutionFailure {
        while let Some(live) = self.scopes.pop() {
            let Err(Exit::Failure(failure)) = self.finish(live, Err(primary.into())) else {
                unreachable!("file finalization preserves a checked failure");
            };
            primary = failure;
        }
        primary
    }
}

unsafe fn read_bytes<'a>(words: *const u64) -> Result<&'a [u8], ExecutionFailure> {
    let [address, len] = unsafe { words.cast::<[u64; 2]>().read() };
    if len == 0 {
        return Ok(&[]);
    }
    if address == 0 || len > isize::MAX as u64 || address.checked_add(len).is_none() {
        return Err(protocol("invalid native byte span"));
    }
    Ok(unsafe { std::slice::from_raw_parts(address as *const u8, len as usize) })
}

unsafe fn read_text<'a>(words: *const u64) -> Result<&'a str, ExecutionFailure> {
    std::str::from_utf8(unsafe { read_bytes(words) }?)
        .map_err(|_| protocol("native effect input is not UTF-8"))
}

fn io_error(errors: &[Arc<Scalar>], id: u64) -> Result<Arc<Scalar>, ExecutionFailure> {
    place(id)
        .and_then(|at| errors.get(at))
        .cloned()
        .ok_or_else(|| protocol("invalid native I/O error reference"))
}

pub(super) fn can_publish(kind: &Kind) -> bool {
    if byte_sequence(kind) {
        return true;
    }
    match kind {
        Kind::Unit | Kind::Bottom | Kind::IoError | Kind::Bytes | Kind::String => true,
        Kind::Result(ok, err) => can_publish(ok) && can_publish(err),
        Kind::Option(item) => can_publish(item),
        Kind::Tuple(items) => items.iter().all(can_publish),
        Kind::Record(fields) => fields.iter().all(|(_, field)| can_publish(field)),
        _ => scalar_type(kind).is_some(),
    }
}

fn width(kind: &Kind) -> usize {
    match kind {
        Kind::Unit | Kind::Bottom => 0,
        Kind::Bytes | Kind::String | Kind::Seq(_) => 2,
        Kind::Result(ok, err) => 1 + width(ok) + width(err),
        Kind::Option(item) => 1 + width(item),
        Kind::Tuple(items) => items.iter().map(width).sum(),
        Kind::Record(fields) => fields.iter().map(|(_, field)| width(field)).sum(),
        _ => 1,
    }
}

fn decode(
    kind: &Kind,
    words: &[u64],
    at: &mut usize,
    run: &Run<'_, '_, '_>,
) -> Result<Scalar, ExecutionFailure> {
    let start = *at;
    let count = width(kind);
    let mut lane = start;
    let word = || {
        words
            .get(start)
            .copied()
            .ok_or_else(|| protocol("truncated native result"))
    };
    let value = match kind {
        Kind::Unit => Scalar::Unit,
        Kind::Int(_) | Kind::I64 | Kind::U8 => Scalar::int(word()? as i64),
        Kind::F32 => Scalar::F32(f32::from_bits(word()? as u32)),
        Kind::Real => Scalar::Real(f64::from_bits(word()?)),
        Kind::Bool => match word()? {
            0 => Scalar::Bool(false),
            1 => Scalar::Bool(true),
            _ => return Err(protocol("invalid native Boolean")),
        },
        Kind::IoError => (*io_error(&run.errors, word()?)?).clone(),
        Kind::Bytes | Kind::String => {
            let owner = words
                .get(start..start + 2)
                .ok_or_else(|| protocol("truncated native result"))?;
            let bytes = take_bytes([owner[0], owner[1]]);
            if *kind == Kind::Bytes {
                Scalar::Bytes(bytes.into())
            } else {
                let text = String::from_utf8(bytes);
                Scalar::String(text.map_err(|_| protocol("invalid native text"))?.into())
            }
        }
        Kind::Seq(_) => {
            let count = words.get(start + 1).copied();
            let count = count.ok_or_else(|| protocol("truncated native result"))?;
            let chunks = take_chunks([word()?, count]);
            Scalar::Seq(
                chunks
                    .into_iter()
                    .map(|c| Scalar::Bytes(c.into()))
                    .collect(),
            )
        }
        Kind::Option(item) => match word()? {
            0 => Scalar::Option(None),
            1 => Scalar::Option(Some(decode(item, words, &mut (start + 1), run)?.into())),
            _ => return Err(protocol("invalid native Option tag")),
        },
        Kind::Result(ok, err) => match word()? {
            0 => Scalar::ok(decode(ok, words, &mut (start + 1), run)?),
            1 => Scalar::Result(Err(
                decode(err, words, &mut (start + 1 + width(ok)), run)?.into()
            )),
            _ => return Err(protocol("invalid native Result tag")),
        },
        Kind::Tuple(items) => Scalar::Tuple(
            items
                .iter()
                .map(|item| decode(item, words, &mut lane, run))
                .collect::<Result<Vec<_>, _>>()?
                .into(),
        ),
        Kind::Record(fields) => Scalar::Record(
            fields
                .iter()
                .map(|(name, kind)| {
                    Ok((name.as_str().into(), decode(kind, words, &mut lane, run)?))
                })
                .collect::<Result<Vec<_>, ExecutionFailure>>()?
                .into(),
        ),
        _ => return Err(protocol("unsupported native result kind")),
    };
    *at = start + count;
    Ok(value)
}

fn protocol(message: &str) -> ExecutionFailure {
    ExecutionFailure::new(FailureClass::Diagnostic, "native effects", message)
}
