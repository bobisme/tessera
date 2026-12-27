use super::{Block, Evaluation, Exit, Kind, Plan, Scalar, ScalarOp, Step, collections, resources};
use crate::modules::{EffectBindings, ScopedFile};
use crate::observe::coverage::ScalarEvent;
use crate::{ExecutionFailure, FailureClass};
use std::{
    collections::BTreeSet,
    fmt,
    sync::{Arc, Mutex},
};

mod words;
use super::integer::Integer;
use super::items::Items;
use super::table_storage::{Key, Table};

fn word_whitespace(ch: char) -> bool {
    use icu_properties::{CodePointSetData, props::WhiteSpace};
    CodePointSetData::new::<WhiteSpace>().contains(ch)
}

/// In a second run, the program has the function, which `library_symbols` asked for
/// before the first step. It fails only without memory, and then this ends the process as
/// every allocation of the evaluator does.
fn lowercase_word(word: &str) -> std::borrow::Cow<'_, str> {
    super::library::lower(word).unwrap_or_else(|_| {
        let size = std::alloc::Layout::for_value(word);
        std::alloc::handle_alloc_error(size)
    })
}

/// The continuation owns the producer state, including any resource guards.
/// End and failure drop it; yielding moves it to the next pull.
struct Continuation<S>(S);

impl<S> Continuation<S> {
    fn pull<T, E>(
        mut self,
        advance: impl FnOnce(&mut S) -> Result<Option<T>, E>,
    ) -> Result<Option<(T, Self)>, E> {
        Ok(advance(&mut self.0)?.map(|item| (item, self)))
    }
}

#[derive(Clone)]
pub(crate) struct Stream(Arc<Mutex<Option<Continuation<Producer>>>>);

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<stream>")
    }
}

impl PartialEq for Stream {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Stream {
    fn new(producer: Continuation<Producer>) -> Self {
        Self(Arc::new(Mutex::new(Some(producer))))
    }

    fn take(&self) -> Result<Continuation<Producer>, String> {
        // Slot copies share only this move cell. No lock survives an invocation.
        self.0
            .lock()
            .expect("stream move cell")
            .take()
            .ok_or_else(|| CONSUMED_STREAM.into())
    }

    pub(super) fn file(step: &Step, index: usize, path: Scalar, count: i64) -> Result<Self, Exit> {
        let count = u64::try_from(count)
            .ok()
            .filter(|count| *count > 0)
            .ok_or_else(|| {
                precondition(step, "streamFile", "streamFile needs a positive chunk size")
            })?;
        Ok(Self::new(Continuation(Producer {
            source: Source::File {
                path,
                count,
                site: index,
            },
            mappers: vec![],
        })))
    }

    pub(super) fn cancel(&self, step: &Step) -> Result<Scalar, Exit> {
        drop(
            self.take()
                .map_err(|error| precondition(step, "cancelStream", error))?,
        );
        Ok(Scalar::Unit)
    }

    pub(super) fn take_file(
        &self,
        plan: &Plan,
        step: &Step,
        bound: i64,
        provider: &mut EffectBindings<'_>,
    ) -> Result<Scalar, Exit> {
        let bound = take_bound(step, bound)?;
        let continuation = self
            .take()
            .map_err(|error| precondition(step, "takeUpTo", error))?;
        let mut open = None;
        let result = consume_pulls(
            continuation,
            |producer| {
                resources::before_provider_step(step, provider).map_err(Exit::from)?;
                let Source::File { path, count, site } = &producer.source else {
                    unreachable!("native stream producer is a file");
                };
                read_chunk(*count, path, *site, &plan.steps[*site], &mut open, provider)
            },
            |pull| collect_items(bound, pull),
        );
        finish_consumption(plan, Some(provider), open, result)
    }
}

fn precondition(step: &Step, op: &str, message: impl Into<String>) -> Exit {
    resources::at(
        step,
        op,
        ExecutionFailure::new(FailureClass::Precondition, op, message),
    )
    .into()
}

fn take_bound(step: &Step, bound: i64) -> Result<usize, Exit> {
    usize::try_from(bound).map_err(|_| {
        precondition(
            step,
            "takeUpTo",
            "takeUpTo needs a nonnegative bound in range",
        )
    })
}

pub(super) const CONSUMED_STREAM: &str = "stream was already consumed";
pub(super) const WORD_LIMITS: &str = "word frequency limits must be nonnegative and in range";

struct Producer {
    source: Source,
    mappers: Vec<Callback>,
}

enum Source {
    Items {
        items: Items<Scalar>,
        cursor: usize,
    },
    Unfold {
        state: Scalar,
        step: Callback,
    },
    File {
        path: Scalar,
        count: u64,
        site: usize,
    },
}

// Scoped provider handles need not be Send. Once the consumer moves the
// continuation out of its slot, this local owner keeps the one live cursor
// across its pulls, and hands it back for cleanup on every exit.
struct OpenFile {
    site: usize,
    file: Box<dyn ScopedFile>,
}

struct Callback {
    region: Region,
    captures: Vec<(usize, Scalar)>,
}

#[derive(Clone, Debug)]
pub(crate) struct Region {
    pub(crate) argument: usize,
    pub(crate) body: Block,
    pub(crate) captures: Vec<usize>,
}

#[derive(Clone, Debug)]
pub(crate) enum StreamOp {
    From,
    File { count: usize },
    Unfold(Region),
    Map(Region),
    Item,
    State,
    Take(usize),
    WordFrequencies(usize),
    Cancel,
}

impl StreamOp {
    pub(crate) fn builtin(name: &str) -> bool {
        matches!(
            name,
            "streamFrom"
                | "unfoldStream"
                | "mapStream"
                | "takeUpTo"
                | "cancelStream"
                | "unicodeWordFrequencies"
        )
    }

    pub(super) fn name(&self) -> &'static str {
        match self {
            Self::From => "streamFrom",
            Self::File { .. } => "streamFile",
            Self::Unfold(_) => "unfoldStream",
            Self::Map(_) => "mapStream",
            Self::Item | Self::State => "stream callback argument",
            Self::Take(_) => "takeUpTo",
            Self::WordFrequencies(_) => "unicodeWordFrequencies",
            Self::Cancel => "cancelStream",
        }
    }

    pub(super) fn region(&self) -> Option<&Region> {
        match self {
            Self::Unfold(region) | Self::Map(region) => Some(region),
            _ => None,
        }
    }

    pub(super) fn operand(&self) -> Option<usize> {
        match self {
            Self::Take(bound) | Self::WordFrequencies(bound) | Self::File { count: bound } => {
                Some(*bound)
            }
            _ => self.region().map(|region| region.body.result),
        }
    }

    pub(super) fn kind(&self, src: &Kind, slots: &[Kind]) -> Result<Kind, String> {
        let name = self.name();
        src.require_public(name)?;
        let stream = |item: Kind, error: Kind| Kind::Stream(item.into(), error.into());
        let parts = || match src {
            Kind::Stream(item, error) => Ok((item.as_ref(), error.as_ref())),
            _ => Err(format!("{name} expects a Stream, got {src}")),
        };
        Ok(match self {
            Self::From => stream(
                src.linear_element()
                    .ok_or_else(|| format!("{name} expects a sequence or vector, got {src}"))?
                    .clone(),
                Kind::Bottom,
            ),
            Self::File { count } => {
                resources::check_path(src, name)?;
                slots[*count].require_public(name)?;
                if !slots[*count].integer() {
                    return Err(format!(
                        "{name} needs an Int chunk size, got {}",
                        slots[*count]
                    ));
                }
                stream(Kind::Bytes, Kind::IoError)
            }
            Self::Unfold(region) => {
                let result = &slots[region.body.result];
                let invalid = || {
                    format!(
                        "{name} step must return Result (Option (Item, State)) Error, got {result}"
                    )
                };
                let Kind::Result(value, error) = result else {
                    return Err(invalid());
                };
                if **value == Kind::Bottom {
                    return Ok(stream(Kind::Bottom, error.as_ref().clone()));
                }
                let Kind::Option(pair) = value.as_ref() else {
                    return Err(invalid());
                };
                if **pair == Kind::Bottom {
                    return Ok(stream(Kind::Bottom, error.as_ref().clone()));
                }
                let Kind::Tuple(items) = pair.as_ref() else {
                    return Err(invalid());
                };
                let [item, state] = items.as_ref() else {
                    return Err(invalid());
                };
                if !src.accepts(state) {
                    return Err(format!(
                        "{name} step must preserve state type {src}, got {state}"
                    ));
                }
                stream(item.clone(), error.as_ref().clone())
            }
            Self::Map(region) => {
                let (_, prior_error) = parts()?;
                let result = &slots[region.body.result];
                let Kind::Result(item, error) = result else {
                    return Err(format!("{name} mapper must return Result, got {result}"));
                };
                let error = prior_error.common(error).ok_or_else(|| {
                    format!("{name} needs compatible stream and mapper errors, got {prior_error} and {error}")
                })?;
                stream(item.as_ref().clone(), error)
            }
            Self::Item => parts()?.0.clone(),
            Self::State => src.clone(),
            Self::Take(bound) => {
                let (item, error) = parts()?;
                slots[*bound].require_public(name)?;
                if !slots[*bound].integer() {
                    return Err(format!("{name} needs an Int bound, got {}", slots[*bound]));
                }
                Kind::result(Kind::seq(item.clone()), error.clone())
            }
            Self::WordFrequencies(limits) => {
                let (item, error) = parts()?;
                let limits = &slots[*limits];
                limits.require_public(name)?;
                if !matches!(limits, Kind::Tuple(parts)
                    if parts.len() == 3 && parts.iter().all(Kind::integer))
                    || *item != Kind::Bytes
                    || !matches!(error, Kind::IoError | Kind::Bottom)
                {
                    return Err(format!(
                        "{name} needs (Int, Int, Int) limits and Stream Bytes IOError"
                    ));
                }
                let counts = Kind::Map(Kind::String.into(), Kind::INT.into());
                Kind::result(Kind::result(counts, Kind::Bool), Kind::IoError)
            }
            Self::Cancel => {
                parts()?;
                Kind::Unit
            }
        })
    }
}

impl Kind {
    pub(super) fn has_stream(&self) -> bool {
        match self {
            Self::Stream(..) => true,
            Self::Seq(el)
            | Self::Set(el)
            | Self::Dense(el, _)
            | Self::Option(el)
            | Self::Branded(_, _, el)
            | Self::Secret(el) => el.has_stream(),
            Self::Map(a, b) | Self::Result(a, b) | Self::Transition(a, b) => {
                a.has_stream() || b.has_stream()
            }
            Self::Tuple(items) => items.iter().any(Self::has_stream),
            Self::Record(fields) => fields.iter().any(|(_, kind)| kind.has_stream()),
            _ => false,
        }
    }
}

pub(super) fn captures<'a>(body: &'a Block, steps: &'a [Step]) -> impl Iterator<Item = usize> + 'a {
    steps
        .iter()
        .filter(|step| !matches!(step.op, ScalarOp::Stream(StreamOp::Item | StreamOp::State)))
        .flat_map(|step| std::iter::once(step.src).chain(step.op.operands()))
        .chain(std::iter::once(body.result))
        .filter(|&id| id <= body.steps.start)
}

pub(super) fn captures_stream(body: &Block, steps: &[Step], slots: &[Kind]) -> bool {
    captures(body, steps).any(|id| slots[id].has_stream())
}

pub(super) fn check_operands(
    op: &mut ScalarOp,
    source: usize,
    previous: &[Step],
    slots: &[Kind],
) -> Result<(), String> {
    if slots[source].has_stream()
        && !matches!(
            op,
            ScalarOp::Ascribe(..)
                | ScalarOp::Stream(
                    StreamOp::Item
                        | StreamOp::Map(_)
                        | StreamOp::Take(_)
                        | StreamOp::WordFrequencies(_)
                        | StreamOp::Cancel
                )
        )
    {
        return Err(format!(
            "{} cannot use a Stream as ordinary data",
            op.name()
        ));
    }
    if !matches!(op, ScalarOp::Select { lazy: true, .. } | ScalarOp::Match(_))
        && op.operands().any(|id| slots[id].has_stream())
    {
        return Err(format!(
            "{} cannot use a Stream as ordinary data",
            op.name()
        ));
    }
    if let ScalarOp::Stream(StreamOp::Unfold(region) | StreamOp::Map(region)) = op {
        let body = &region.body;
        let captures: BTreeSet<_> = captures(body, &previous[body.steps.clone()]).collect();
        if captures.iter().any(|&id| slots[id].has_stream()) {
            return Err("a stream callback cannot capture another Stream".into());
        }
        if captures.iter().any(|&id| slots[id].contains_brand(None)) {
            return Err("a stream callback cannot capture a scoped origin".into());
        }
        region.captures = captures.into_iter().collect();
    }
    Ok(())
}

impl Callback {
    fn capture(region: &Region, values: &[Scalar]) -> Self {
        Self {
            region: region.clone(),
            captures: region
                .captures
                .iter()
                .map(|&id| (id, values[id].clone()))
                .collect(),
        }
    }
}

// An expected item error stays in the language's Result channel. An
// interpreter fault (including cancellation) unwinds the whole evaluation.
enum PullError {
    Expected(Arc<Scalar>),
    Exit(Box<Exit>),
}

impl From<Exit> for PullError {
    fn from(exit: Exit) -> Self {
        Self::Exit(Box::new(exit))
    }
}

fn result_payload(result: Scalar) -> Result<Arc<Scalar>, PullError> {
    let Scalar::Result(result) = result else {
        unreachable!("checked stream callback result");
    };
    result.map_err(PullError::Expected)
}

fn file_error(site: &Step, operation: &str, error: crate::modules::ProviderError) -> PullError {
    match resources::provider_error(site, operation, error) {
        Ok(Scalar::Result(Err(error))) => PullError::Expected(error),
        Err(exit) => exit.into(),
        _ => unreachable!("provider error result"),
    }
}

fn read_chunk(
    count: u64,
    path: &Scalar,
    index: usize,
    site: &Step,
    open: &mut Option<OpenFile>,
    provider: &mut EffectBindings<'_>,
) -> Result<Option<Scalar>, PullError> {
    let file = match open {
        Some(open) => &mut open.file,
        None => {
            let file = provider
                .open_read(resources::path_of(path))
                .map_err(|error| file_error(site, "streamFile.acquire", error))?;
            &mut open.insert(OpenFile { site: index, file }).file
        }
    };
    let bytes = provider
        .file_operation(|| file.read_up_to(count))
        .map_err(|error| file_error(site, "streamFile.read", error))?;
    Ok((!bytes.is_empty()).then(|| Scalar::Bytes(bytes.into())))
}

fn consume_pulls(
    continuation: Continuation<Producer>,
    mut advance: impl FnMut(&mut Producer) -> Result<Option<Scalar>, PullError>,
    consume: impl FnOnce(
        &mut dyn FnMut() -> Result<Option<Scalar>, PullError>,
    ) -> Result<Scalar, PullError>,
) -> Result<Scalar, Exit> {
    let mut continuation = Some(continuation);
    let result = consume(&mut || {
        let Some(current) = continuation.take() else {
            return Ok(None);
        };
        let next = current.pull(&mut advance)?;
        Ok(next.map(|(item, next)| {
            continuation = Some(next);
            item
        }))
    });
    match result {
        Ok(value) => Ok(Scalar::ok(value)),
        Err(PullError::Expected(error)) => Ok(Scalar::Result(Err(error))),
        Err(PullError::Exit(exit)) => Err(*exit),
    }
}

fn finish_consumption(
    plan: &Plan,
    provider: Option<&mut EffectBindings<'_>>,
    open: Option<OpenFile>,
    result: Result<Scalar, Exit>,
) -> Result<Scalar, Exit> {
    match open {
        Some(OpenFile { site, file }) => resources::finish_file(
            &plan.steps[site],
            ["streamFile.join", "streamFile.release"],
            provider.expect("an open stream has a provider"),
            file,
            result,
        ),
        None => result,
    }
}

fn collect_items(
    bound: usize,
    pull: &mut dyn FnMut() -> Result<Option<Scalar>, PullError>,
) -> Result<Scalar, PullError> {
    let mut items = Vec::new();
    for _ in 0..bound {
        let Some(item) = pull()? else { break };
        items.push(item);
    }
    Ok(Scalar::Seq(items.into()))
}

impl Plan {
    fn invoke_stream<const RECORD: bool>(
        &self,
        callback: &Callback,
        argument: Scalar,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Arc<Scalar>, PullError> {
        let saved = callback
            .captures
            .iter()
            .map(|(id, value)| (*id, std::mem::replace(&mut run.values[*id], value.clone())))
            .collect::<Vec<_>>();
        run.values[callback.region.argument] = argument;
        let body = &callback.region.body;
        let result = self.eval_boundary::<RECORD>(body, run, record);
        run.values[body.steps.start + 1..=body.steps.end].fill(Scalar::Unit);
        for (id, value) in saved {
            run.values[id] = value;
        }
        result_payload(result?)
    }

    fn advance_stream<const RECORD: bool>(
        &self,
        producer: &mut Producer,
        open: &mut Option<OpenFile>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Option<Scalar>, PullError> {
        let mut item = match &mut producer.source {
            Source::Items { items, cursor } => {
                let Some(item) = items.nth(*cursor) else {
                    return Ok(None);
                };
                *cursor += 1;
                item
            }
            Source::Unfold { state, step } => {
                let result = self.invoke_stream::<RECORD>(step, state.clone(), run, record)?;
                let Scalar::Option(next) = result.as_ref() else {
                    unreachable!("checked unfold result");
                };
                let Some(next) = next else { return Ok(None) };
                let Scalar::Tuple(pair) = next.as_ref() else {
                    unreachable!("checked unfold pair");
                };
                let [item, next] = pair.as_ref() else {
                    unreachable!("checked unfold pair length");
                };
                collections::check_value(next, &self.slots[step.region.argument]).map_err(|e| {
                    Exit::Failure(ExecutionFailure::new(
                        FailureClass::Postcondition,
                        "unfoldStream",
                        e,
                    ))
                })?;
                *state = next.clone();
                item.clone()
            }
            Source::File { path, count, site } => {
                let provider = run.provider.as_deref_mut().expect("explicit provider");
                let chunk = read_chunk(*count, path, *site, &self.steps[*site], open, provider)?;
                let Some(chunk) = chunk else { return Ok(None) };
                chunk
            }
        };
        for mapper in &producer.mappers {
            item = self
                .invoke_stream::<RECORD>(mapper, item, run, record)?
                .as_ref()
                .clone();
        }
        Ok(Some(item))
    }

    fn consume_stream<const RECORD: bool>(
        &self,
        step: &Step,
        continuation: Continuation<Producer>,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
        consume: impl FnOnce(
            &mut dyn FnMut() -> Result<Option<Scalar>, PullError>,
        ) -> Result<Scalar, PullError>,
    ) -> Result<Scalar, Exit> {
        let mut open = None;
        let result = consume_pulls(
            continuation,
            |producer| {
                if let Some(provider) = run.provider.as_deref_mut() {
                    resources::before_provider_step(step, provider).map_err(Exit::from)?;
                }
                self.advance_stream::<RECORD>(producer, &mut open, run, record)
            },
            consume,
        );
        finish_consumption(self, run.provider.as_deref_mut(), open, result)
    }

    pub(super) fn eval_stream<const RECORD: bool>(
        &self,
        index: usize,
        run: &mut Evaluation<'_, '_, '_>,
        record: &mut impl FnMut(ScalarEvent),
    ) -> Result<Scalar, Exit> {
        let step = &self.steps[index];
        let ScalarOp::Stream(op) = &step.op else {
            unreachable!("stream operation");
        };
        let failure = |message: String| {
            let mut error = ExecutionFailure::new(FailureClass::Precondition, op.name(), message);
            error.declaration = step.origin.clone().map(Box::new);
            error.call = step.call.clone().map(Box::new);
            Exit::Failure(error)
        };
        let input = &run.values[step.src];
        let take = || {
            let Scalar::Stream(stream) = input else {
                unreachable!("checked stream input")
            };
            stream.take().map_err(failure)
        };
        let stream = |source| {
            Scalar::Stream(Stream::new(Continuation(Producer {
                source,
                mappers: vec![],
            })))
        };
        Ok(match op {
            StreamOp::From => stream(Source::Items {
                items: super::sums::snapshot(input),
                cursor: 0,
            }),
            StreamOp::File { count } => {
                let Scalar::Int(count) = &run.values[*count] else {
                    unreachable!("checked streamFile size");
                };
                Scalar::Stream(Stream::file(
                    step,
                    index,
                    input.clone(),
                    count.word_or_error()?,
                )?)
            }
            StreamOp::Unfold(region) => stream(Source::Unfold {
                state: input.clone(),
                step: Callback::capture(region, &run.values),
            }),
            StreamOp::Map(region) => {
                let mut continuation = take()?;
                continuation
                    .0
                    .mappers
                    .push(Callback::capture(region, &run.values));
                Scalar::Stream(Stream::new(continuation))
            }
            StreamOp::Item | StreamOp::State => run.values[index + 1].clone(),
            StreamOp::Cancel => {
                let Scalar::Stream(stream) = input else {
                    unreachable!("checked stream input")
                };
                stream.cancel(step)?
            }
            StreamOp::Take(bound) => {
                let Scalar::Int(bound) = &run.values[*bound] else {
                    unreachable!("checked stream bound");
                };
                let bound = take_bound(step, bound.word_or_error()?)?;
                return self.consume_stream::<RECORD>(step, take()?, run, record, |pull| {
                    collect_items(bound, pull)
                });
            }
            StreamOp::WordFrequencies(limits) => {
                let Scalar::Tuple(limits) = &run.values[*limits] else {
                    unreachable!("checked word frequency limits");
                };
                let [Scalar::Int(bytes), Scalar::Int(word), Scalar::Int(keys)] = limits.as_ref()
                else {
                    unreachable!("checked word frequency limit fields");
                };
                let limit = |value: &Integer| {
                    let value = value.word_or_error().ok();
                    (value.and_then(|value| usize::try_from(value).ok()))
                        .ok_or_else(|| failure(WORD_LIMITS.into()))
                };
                let mut counter =
                    words::WordCounter::new(limit(bytes)?, limit(word)?, limit(keys)?);
                return self.consume_stream::<RECORD>(step, take()?, run, record, |pull| {
                    let invalid =
                        |error: crate::modules::IoError| file_error(step, op.name(), error.into());
                    while let Some(item) = pull()? {
                        let Scalar::Bytes(bytes) = item else {
                            unreachable!("checked byte stream");
                        };
                        counter.push(&bytes).map_err(invalid)?;
                    }
                    counter.finish().map_err(invalid)
                });
            }
        })
    }
}

super::stored::stored! { struct Region { argument, body, captures } }
super::stored::stored! {
    enum StreamOp {
        From, File { count }, Unfold(region), Map(region), Item, State, Take(count),
        WordFrequencies(limits), Cancel,
    }
}

#[cfg(test)]
mod tests {
    use super::Continuation;
    use std::cell::Cell;

    #[test]
    fn continuation_transfers_cleanup_and_releases_on_end_error_or_drop() {
        struct Guard<'a>(&'a Cell<u32>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        for finish in [Some(Ok(None)), Some(Err(())), None] {
            let released = Cell::new(0);
            let mut stream = Continuation(Guard(&released));
            for item in [1, 2] {
                let (actual, next) = stream.pull(|_| Ok::<_, ()>(Some(item))).unwrap().unwrap();
                assert_eq!(item, actual);
                assert_eq!(released.get(), 0);
                stream = next;
            }
            if let Some(result) = finish {
                let result = stream.pull(|_| result);
                assert!(!matches!(result, Ok(Some(((), _)))));
            } else {
                drop(stream);
            }
            assert_eq!(released.get(), 1);
        }
    }
}
