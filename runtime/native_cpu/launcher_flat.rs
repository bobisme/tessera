//! Standalone admission, publication and dynamic bounds diagnostics for flat
//! collections. Kernel execution stays in the verified emitted object.
use super::arrays::vector_input;
use super::{
    Failure, Options, Rejection, bytes_v1,
    flat_wire::{
        Container, Detail, FAILURE_WORDS, Kind, Metadata, Output, RowField, Value as Layout,
        descriptor::{self, schema},
    },
    format_result, parse,
    random_v1::keys,
    read_input,
    rows_v1::{self, Block, Cell, Rows},
    sequence_i64_v1, snapshot_unavailable, tessera_launcher_entry_v1, utf8_v1, wire,
};
use serde_json::Value;
use std::{
    alloc,
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet},
    fmt::Write as _,
    ptr, slice,
};

/// The invocation behind an entry with effects. It owns every value that the
/// entry's words only name.
#[cfg_attr(not(feature = "ordered-provider"), allow(dead_code))]
pub(super) trait Host {
    /// The hidden argument that follows the entry's own.
    fn context(&mut self, metadata: &Metadata<'static>) -> u64;

    /// Check that a successful entry left no failure or open scope.
    fn complete(&mut self) -> Result<(), Rejection<'static>>;

    /// Close open scopes after a checked failure at `site`, whose own
    /// diagnostic is `primary` unless an effect failed there.
    fn fail(&mut self, site: usize, primary: Rejection<'static>) -> Rejection<'static>;

    /// The text of a value that a word of the result names.
    fn show(&self, kind: Kind, word: u64) -> Option<String>;

    /// The failure of an entry that returned this I/O error.
    fn returned(&self, word: u64) -> Rejection<'static>;

    /// The failure of an entry that returned another error holding this one.
    fn wrapped(&self, returned: Failure<'static>, word: u64) -> Rejection<'static>;

    /// Whether this error is an IOError, and not a RandomError.
    fn is_io(&self, word: u64) -> bool;
}

pub(super) fn run(
    metadata: Metadata<'static>,
    options: Options<'_>,
    mut host: Option<&mut dyn Host>,
) -> Result<String, Rejection<'static>> {
    if options.snapshot.is_some() {
        return Err(snapshot_unavailable().into());
    }
    let numbers = number_axes(&metadata.params);
    if options.dims.is_some() && (numbers.is_none() || host.is_some()) {
        return Err(Failure::diagnostic("--dims requires an array signature").into());
    }
    if options.work.is_some() || options.termination || options.memory.is_some() {
        if let (Some(_), Some((message, json))) = (options.memory, metadata.memory_refusal)
            && options.work.is_none()
            && !options.termination
        {
            return Err(Rejection::Static { message, json });
        }
        let option = if options.work.is_some() {
            "--max-work"
        } else if options.termination {
            "--require-termination"
        } else {
            "--max-memory"
        };
        return Err(Failure::unsupported(
            "execution limits",
            "native-ssa",
            format!("{option} is not supported by the native flat collection launcher"),
        )
        .into());
    }
    let raw = match options.input.unwrap_or("-") {
        // As in the interpreter, an ordered entry that takes no arguments
        // does not wait for standard input.
        "-" if host.is_some() && metadata.params.is_empty() => String::new(),
        path => read_input(path)?,
    };
    let precondition = |message: String| Failure {
        declaration: metadata.declaration,
        ..Failure::new(
            "precondition",
            "input",
            format!("{}{message}", metadata.message_prefix),
        )
    };
    let mut args = Vec::new();
    let mut spans = Inputs::default();
    let mut values = Vec::new();
    let settled: Vec<_>;
    let arity = |actual| {
        let expected = metadata.params.len();
        if actual == expected {
            Ok(())
        } else {
            Err(precondition(format!(
                "expected {expected} scalar arguments, got {actual}"
            )))
        }
    };
    if metadata.params.iter().any(requires_json) {
        let (listed, given) = match &numbers {
            Some((axes, whole)) => {
                let axes: Vec<Vec<_>> = axes
                    .iter()
                    .map(|axes| axes.iter().map(Cow::as_ref).collect())
                    .collect();
                let axes: Vec<_> = axes.iter().map(Vec::as_slice).collect();
                vector_input::plain_list(&raw, &axes, whole, options.dims.unwrap_or(""))
                    .map_err(&precondition)?
            }
            None => Default::default(),
        };
        let raw = listed.unwrap_or(raw);
        values = serde_json::from_str::<Vec<Value>>(&raw)
            .map_err(|error| precondition(format!("expected a JSON argument array: {error}")))?;
        arity(values.len())?;
        let mut extents: Vec<Extent<'_>> = given
            .iter()
            .map(|(name, &length)| (name.as_str(), length, "--dims".into()))
            .collect();
        for (i, (layout, value)) in metadata.params.iter().zip(&values).enumerate() {
            compare_extents(layout, value, &format!("argument {}", i + 1), &mut extents)
                .map_err(&precondition)?;
        }
        let mut params = &metadata.params;
        if metadata.needs_extents() {
            settled = (params.iter().enumerate())
                .map(|(i, layout)| {
                    settle_extents(layout, &extents)
                        .map(|(_, layout)| layout)
                        .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))
                })
                .collect::<Result<_, _>>()?;
            params = &settled;
        }
        for (i, (layout, value)) in params.iter().zip(&values).enumerate() {
            admit_value(layout, value, &mut args, &mut spans)
                .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?;
        }
    } else {
        let words = match vector_input::list_words(&raw) {
            Some(words) => words.map_err(&precondition)?,
            None => raw.split_whitespace().collect(),
        };
        arity(words.len())?;
        for (i, (layout, word)) in metadata.params.iter().zip(words).enumerate() {
            admit_word(layout, word, &mut args)
                .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?;
        }
    }

    if let Some(host) = &mut host {
        args.push(host.context(&metadata));
    }
    let mut result = vec![0; metadata.result.words()];
    let mut failure = [0; FAILURE_WORDS];
    // Verified word signature and disjoint result/failure buffers. The
    // parsed strings and canonical word spans stay live through the call.
    let status = unsafe {
        tessera_launcher_entry_v1(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr())
    };
    drop((values, spans));
    match status {
        0 | 2 => {
            if let Some(host) = &mut host {
                host.complete()?;
            }
            // Writing the result releases it, and an error can lie in a box.
            let mut wrapped = (0, 0);
            if cfg!(feature = "ordered-provider")
                && let Output::Main(Layout::Result(cases)) = &metadata.result
                && result[0] == 1
            {
                let start = 1 + cases[0].words();
                if let Some(host) = host.as_deref() {
                    wrapped = io_errors(&cases[1], &|at| result[start + at], host);
                }
            }
            let show = |kind, word| host.as_deref()?.show(kind, word);
            let output = match &metadata.result {
                Output::Single(kind) if kind.needs_host() && kind.words() == 1 => {
                    show(*kind, result[0]).map(|value| format!("result: {value}"))
                }
                Output::Single(kind) => single(*kind, [result[0], result.get(1).map_or(0, |&w| w)])
                    .map(|value| format!("result: {value}")),
                output => structured(output, &result, &show),
            }
            .ok_or_else(|| {
                Failure::internal("native kernel returned an invalid flat collection result")
            })?;
            if let Output::Main(layout) = &metadata.result
                && let Some(error) = output.strip_prefix("result: Err")
            {
                if let Layout::Result(cases) = layout
                    && let [ok, Layout::Leaf(Kind::IoError)] = cases.as_ref()
                    && let Some(host) = &host
                {
                    return Err(host.returned(result[1 + ok.words()]));
                }
                let returned = Failure {
                    declaration: metadata.declaration,
                    ..Failure::new(
                        "returned_error",
                        "result",
                        format!("{}entry returned Err{error}", metadata.message_prefix),
                    )
                };
                return Err(match (&host, wrapped) {
                    (Some(host), (1, error)) => host.wrapped(returned, error),
                    _ => returned.into(),
                });
            }
            Ok(format!("⟨{output}⟩\n"))
        }
        1 => {
            let primary = diagnostic(&metadata, failure).unwrap_or_else(Rejection::from);
            Err(match host {
                Some(host) => host.fail(failure[0] as usize, primary),
                None => primary,
            })
        }
        _ => Err(Failure::internal("native kernel returned an invalid failure status").into()),
    }
}

/// How many I/O errors are directly inside the case that a variant holds, and
/// the last of them. A case without a name holds the box of another variant.
fn io_errors(layout: &Layout<'_>, word: &dyn Fn(usize) -> u64, host: &dyn Host) -> (usize, u64) {
    let mut found = (0, 0);
    let Layout::Variant(cases) = layout else {
        return found;
    };
    let (tag, mut at) = (word(0), 1);
    for (number, case) in cases.iter().enumerate() {
        for field in &case.fields {
            if number as u64 == tag {
                match field {
                    Layout::Leaf(Kind::IoError) if host.is_io(word(at)) => {
                        found = (found.0 + 1, word(at));
                    }
                    Layout::Boxed(member) if case.name.is_empty() => {
                        let rows = unsafe { Rows::read(word(at), 1) };
                        return io_errors(member, &|at| rows.word(0, at), host);
                    }
                    _ => {}
                }
            }
            at += field.words();
        }
    }
    found
}

/// Whether a JSON number is whole and needs more than 64 bits. The reader keeps
/// only the nearest F64 of most of them, so they must not become an Int.
fn beyond_word(value: &Value) -> bool {
    value.as_i64().is_none()
        && (value.as_f64())
            .is_some_and(|x| x.fract() == 0.0 && x.abs() >= 9_223_372_036_854_775_808.0)
}

fn integer(value: &Value) -> Result<i64, String> {
    value.as_i64().ok_or_else(|| {
        let beyond = beyond_word(value);
        if beyond {
            "expected a whole number of at most 64 bits"
        } else {
            "expected Int"
        }
        .into()
    })
}

fn pair(value: &Value, expected: impl FnOnce() -> String) -> Result<&[Value], String> {
    value
        .as_array()
        .filter(|items| items.len() == 2)
        .map(Vec::as_slice)
        .ok_or_else(expected)
}

/// Argument storage that a call borrows.
#[allow(dead_code)] // Held only until the call returns.
enum Input {
    Words(Vec<i64>),
    Rows(Block),
    Bytes(Vec<u8>),
}

#[derive(Default)]
struct Inputs {
    held: Vec<Input>,
    /// The schema of each nested collection layout, by its address.
    schemas: HashMap<usize, u64>,
}

impl Inputs {
    fn push(&mut self, input: Input) {
        self.held.push(input);
    }

    /// The schema of the rows of a container with these items. Its descriptor
    /// outlives the call, because the result may contain copies of these rows.
    fn schema(&mut self, container: Container, item: &Layout<'_>) -> Result<u64, String> {
        let address = ptr::from_ref(item) as usize;
        if let Some(&schema) = self.schemas.get(&address) {
            return Ok(schema);
        }
        let mut entries = Vec::new();
        descriptor::describe(container, item, &mut entries);
        let (text, offsets) =
            descriptor::encode(&mut entries).ok_or("a row layout is too large")?;
        let bytes: &'static mut [u64] = vec![0; text.len().div_ceil(8) + 2].leak();
        let start = bytes.as_mut_ptr().cast::<u8>();
        unsafe { ptr::copy_nonoverlapping(text.as_ptr(), start, text.len()) };
        let schema = start as u64 + offsets[0] as u64;
        self.schemas.insert(address, schema);
        Ok(schema)
    }
}

/// Copy the elements of a nested collection into one block.
fn admit_collection(
    container: Container,
    item: &Layout<'_>,
    value: &Value,
    args: &mut Vec<u64>,
    spans: &mut Inputs,
    expected: impl Fn() -> String,
) -> Result<(), String> {
    let Some(input) = value.as_array() else {
        return Err(if container == Container::Map {
            "expected a JSON array of map entries".into()
        } else {
            expected()
        });
    };
    let schema = spans.schema(container, item)?;
    let start = spans.held.len();
    let refuse = || -> ! { alloc::handle_alloc_error(alloc::Layout::new::<u64>()) };
    let Some(mut block) = Block::allocate(schema, input.len()) else {
        refuse()
    };
    let mut words = Vec::new();
    for (i, value) in input.iter().enumerate() {
        let at = i + 1;
        words.clear();
        if let (Container::Map, Layout::Tuple(fields)) = (container, item) {
            let entry = pair(value, || {
                format!("map entry {at} must be a [key, value] pair")
            })?;
            for ((field, value), role) in fields.iter().zip(entry).zip(["key", "value"]) {
                admit_value(field, value, &mut words, spans)
                    .map_err(|why| format!("map entry {at} {role}: {why}"))?;
            }
        } else {
            admit_value(item, value, &mut words, spans)
                .map_err(|why| format!("element {at}: {why}"))?;
        }
        if !block.fill(i, &words) {
            refuse();
        }
        // The row holds copies.
        spans.held.truncate(start);
    }
    if container != Container::Sequence {
        block = Block::index(block.rows()).unwrap_or_else(|| refuse());
    }
    args.extend(block.handle());
    spans.push(Input::Rows(block));
    Ok(())
}

fn cell(field: RowField, value: &Value) -> Result<Cell<'_>, String> {
    let cell = match field {
        RowField::Int => value.as_i64().map(Cell::Word),
        RowField::String => value.as_str().map(Cell::Text),
        RowField::Rune => value.as_str().and_then(|text| {
            let mut runes = text.chars();
            let rune = runes.next().filter(|_| runes.next().is_none())?;
            Some(Cell::Word(u32::from(rune).into()))
        }),
    };
    cell.ok_or_else(|| {
        if field == RowField::Int && beyond_word(value) {
            return "expected a whole number of at most 64 bits".into();
        }
        format!("expected {}", field.stock_name())
    })
}

/// `None` when the value is not a JSON array.
fn admit_rows(
    container: Container,
    key: RowField,
    item: Option<RowField>,
    value: &Value,
) -> Option<Result<Block, String>> {
    let Some(input) = value.as_array() else {
        return match container {
            Container::Map => Some(Err("expected a JSON array of map entries".into())),
            Container::Set => Some(Err(format!("expected Seq {}", key.stock_name()))),
            Container::Sequence => None,
        };
    };
    let mut rows = Vec::with_capacity(input.len());
    for (i, value) in input.iter().enumerate() {
        let at = i + 1;
        let row = match (container, item) {
            (_, None) => cell(key, value)
                .map(|key| [key, Cell::Word(0)])
                .map_err(|why| format!("element {at}: {why}")),
            (Container::Map, Some(item)) => pair(value, || {
                format!("map entry {at} must be a [key, value] pair")
            })
            .and_then(|entry| {
                Ok([
                    cell(key, &entry[0]).map_err(|why| format!("map entry {at} key: {why}"))?,
                    cell(item, &entry[1]).map_err(|why| format!("map entry {at} value: {why}"))?,
                ])
            }),
            (_, Some(item)) => pair(value, || {
                let (key, item) = (key.stock_name(), item.stock_name());
                format!("element {at}: expected ({key}, {item})")
            })
            .and_then(|entry| {
                Ok([
                    cell(key, &entry[0]).map_err(|why| format!("element {at}: member 1: {why}"))?,
                    cell(item, &entry[1])
                        .map_err(|why| format!("element {at}: member 2: {why}"))?,
                ])
            }),
        };
        match row {
            Ok(row) => rows.push(row),
            Err(why) => return Some(Err(why)),
        }
    }
    let (schema, count, rows) = (schema(key, item), rows.len(), rows.into_iter());
    let block = if container == Container::Sequence {
        Block::collect(schema, count, rows)
    } else {
        Block::table(schema, count, rows)
    };
    // Parsed input already ends the process when the allocator refuses it.
    Some(Ok(block.unwrap_or_else(|| {
        alloc::handle_alloc_error(alloc::Layout::new::<u64>())
    })))
}

fn requires_json(layout: &Layout<'_>) -> bool {
    match layout {
        Layout::Leaf(kind) => kind.requires_json(),
        Layout::Typed(_, layout) => requires_json(layout),
        Layout::Unit | Layout::Range(..) => false,
        _ => true,
    }
}

/// The axes of every argument, and whether it holds integers.
type Numbers<'a> = (Vec<Vec<Cow<'a, str>>>, Vec<bool>);

/// The same, if the entry has an array and all arguments are numbers or arrays
/// of numbers. Such an entry also reads plain numbers, and takes `--dims`.
fn number_axes<'a>(params: &'a [Layout<'_>]) -> Option<Numbers<'a>> {
    fn whole(kind: Kind) -> Option<bool> {
        match kind {
            Kind::Sequence | Kind::Scalar(wire::Kind::I64) => Some(true),
            Kind::Scalar(wire::Kind::F32 | wire::Kind::F64) => Some(false),
            _ => None,
        }
    }
    let axis = |extent: &'a Layout<'_>| -> Cow<'a, str> {
        match extent {
            Layout::Named(name) => name.as_ref().into(),
            extent => fixed_extent(extent).map_or("_".into(), |n| n.to_string().into()),
        }
    };
    let mut axes = Vec::new();
    let mut integers = Vec::new();
    for param in params {
        let (shape, whole) = match typed(param).1 {
            Layout::Leaf(kind @ Kind::Scalar(_)) => (Vec::new(), whole(*kind)?),
            Layout::Range(..) => (Vec::new(), true),
            extent @ (Layout::Vector(_) | Layout::Named(_)) => (vec![axis(extent)], true),
            Layout::Array(extents, storage) => {
                let whole = match typed(storage).1 {
                    Layout::Leaf(kind) => whole(*kind)?,
                    Layout::Range(..) => true,
                    Layout::Collection(Container::Sequence, item) => match typed(item).1 {
                        Layout::Leaf(kind) => whole(*kind)?,
                        Layout::Range(..) => true,
                        _ => return None,
                    },
                    _ => return None,
                };
                (extents.iter().map(axis).collect(), whole)
            }
            _ => return None,
        };
        axes.push(shape);
        integers.push(whole);
    }
    (axes.iter().any(|shape| !shape.is_empty())).then_some((axes, integers))
}

/// The source type that diagnostics name, and the layout it describes.
fn typed<'a>(layout: &'a Layout<'a>) -> (&'a str, &'a Layout<'a>) {
    match layout {
        Layout::Typed(name, layout) => (name, layout),
        layout => ("", layout),
    }
}

fn admit_word(layout: &Layout<'_>, word: &str, args: &mut Vec<u64>) -> Result<(), String> {
    let (name, layout) = typed(layout);
    let expected = || format!("expected {name}, got '{word}'");
    match layout {
        Layout::Leaf(Kind::Scalar(kind)) => args.push(parse(*kind, word)?),
        Layout::Range(min, max) => {
            let value = word.parse::<i64>().map_err(|_| expected())?;
            if !(min..=max).contains(&&value) {
                return Err(expected());
            }
            args.push(value as u64);
        }
        Layout::Unit if word == "()" => {}
        _ => return Err(expected()),
    }
    Ok(())
}

/// The name of an extent, its length, and where that was found.
type Extent<'a> = (&'a str, usize, String);

/// Compare the lengths that share a name, before any argument is decoded. A
/// value of another type is left for the decoder to report, as in the
/// interpreter (`observe` in src/composite/scalars/symbolic/entry.rs).
fn compare_extents<'a>(
    layout: &'a Layout<'_>,
    value: &Value,
    origin: &str,
    known: &mut Vec<Extent<'a>>,
) -> Result<(), String> {
    match (typed(layout).1, value) {
        (extent @ Layout::Named(_), value) => {
            compare_axes(std::slice::from_ref(extent), value, origin, known)?;
        }
        (Layout::Array(extents, _), value) => compare_axes(extents, value, origin, known)?,
        (Layout::Tuple(layouts), Value::Array(items)) => {
            for (i, (layout, item)) in layouts.iter().zip(items).enumerate() {
                compare_extents(layout, item, &format!("{origin}.{i}"), known)?;
            }
        }
        (Layout::Record(layouts), Value::Object(fields)) => {
            for (key, layout) in layouts {
                if let Some(item) = fields.get(key.as_ref()) {
                    compare_extents(layout, item, &format!("{origin}.{key}"), known)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// The same for the axes of one array. The first item stands for the others,
/// which the decoder compares with it.
fn compare_axes<'a>(
    extents: &'a [Layout<'_>],
    value: &Value,
    origin: &str,
    known: &mut Vec<Extent<'a>>,
) -> Result<(), String> {
    let mut next = Some(value);
    for (axis, extent) in extents.iter().enumerate() {
        let Some(Value::Array(items)) = next else {
            break;
        };
        next = items.first();
        let Layout::Named(name) = extent else {
            continue;
        };
        let here = format!("{origin} axis {axis}");
        let actual = items.len();
        match known.iter().find(|(known, ..)| known == name) {
            Some((_, expected, first)) if *expected != actual => {
                return Err(format!(
                    "Nat '{name}' from {first} is {expected}, but {here} has {actual}"
                ));
            }
            Some(_) => {}
            None => known.push((name, actual, here)),
        }
    }
    Ok(())
}

/// The length that a name has.
fn settled(symbol: &str, known: &[Extent<'_>]) -> Result<usize, String> {
    let found = known.iter().find(|(known, ..)| *known == symbol);
    found
        .map(|(_, extent, _)| *extent)
        .ok_or_else(|| format!("cannot infer Nat '{symbol}' from empty input axes"))
}

/// The name of an array type, with `extent` instead of the `_` of this axis.
fn name_axis(name: &str, rank: usize, axis: usize, extent: usize) -> String {
    let (separator, end) = if rank > 2 { (',', "]") } else { (' ', "") };
    let body = name.strip_suffix(end).unwrap_or(name);
    // The first two ranks separate an extent from the element by a space.
    let mut parts: Vec<_> = body.rsplitn(rank - axis + 1, separator).collect();
    let at = rank - axis - 1;
    let extent = extent.to_string();
    let part = parts[at].replace('_', &extent);
    parts[at] = &part;
    parts.reverse();
    parts.join(&separator.to_string()) + end
}

/// An argument with the lengths that its names have, and its type with
/// them, which diagnostics name. No array gave a length that is missing.
fn settle_extents(
    layout: &Layout<'static>,
    known: &[Extent<'_>],
) -> Result<(String, Layout<'static>), String> {
    let (name, inner) = match layout {
        Layout::Leaf(kind) => return Ok((kind.stock_name().into(), layout.clone())),
        Layout::Typed(name, inner) => (name.as_ref(), inner.as_ref()),
        inner => ("", inner),
    };
    let (name, inner) = match inner {
        Layout::Named(symbol) => {
            let extent = settled(symbol, known)?;
            let layout = Layout::Vector(Some(extent as u64));
            (name_axis(name, 1, 0, extent), layout)
        }
        Layout::Array(extents, storage) => {
            let mut name = name.to_owned();
            let mut found = Vec::with_capacity(extents.len());
            for (axis, extent) in extents.iter().enumerate() {
                found.push(match extent {
                    Layout::Named(symbol) => {
                        let extent = settled(symbol, known)?;
                        name = name_axis(&name, extents.len(), axis, extent);
                        Layout::Vector(Some(extent as u64))
                    }
                    extent => extent.clone(),
                });
            }
            (name, Layout::Array(found, storage.clone()))
        }
        Layout::Tuple(items) => {
            let items = items.iter().map(|item| settle_extents(item, known));
            let (names, items): (Vec<_>, _) =
                items.collect::<Result<Vec<_>, _>>()?.into_iter().unzip();
            (format!("({})", names.join(", ")), Layout::Tuple(items))
        }
        Layout::Record(fields) => {
            let mut names = Vec::new();
            let mut settled = Vec::new();
            for (key, field) in fields {
                let (name, field) = settle_extents(field, known)?;
                names.push(format!("{key}: {name}"));
                settled.push((key.clone(), field));
            }
            (format!("⟨{}⟩", names.join(" ∥ ")), Layout::Record(settled))
        }
        // An entry names extents only in its own products.
        inner => (name.into(), inner.clone()),
    };
    Ok((name.clone(), Layout::Typed(name.into(), inner.into())))
}

/// The items of an array, whose length is checked before any of them.
fn array_items(extent: Option<u64>, value: &Value) -> Result<&[Value], String> {
    let items = value
        .as_array()
        .ok_or("expected a JSON array for a dense axis")?;
    match extent {
        Some(extent) if items.len() as u64 != extent => Err(format!(
            "array extent {} does not match expected {extent}",
            items.len()
        )),
        _ => Ok(items),
    }
}

fn fixed_extent(extent: &Layout<'_>) -> Option<u64> {
    match extent {
        Layout::Vector(extent) => *extent,
        _ => None,
    }
}

/// An Int with bounds, whose type has this name.
fn bounded(
    name: &str,
    bounds: std::ops::RangeInclusive<i64>,
    value: &Value,
) -> Result<i64, String> {
    let value = value.as_i64().filter(|value| bounds.contains(value));
    value.ok_or_else(|| format!("expected {name}"))
}

/// The cells of an array of Int, with or without bounds. `None` for any other
/// element.
fn admit_integers<'v>(
    storage: &Layout<'_>,
    cells: impl Iterator<Item = &'v Value>,
) -> Option<Result<Vec<i64>, String>> {
    let (name, item) = typed(storage);
    Some(match item {
        Layout::Leaf(Kind::Sequence) => cells.map(integer).collect(),
        Layout::Range(min, max) => cells.map(|cell| bounded(name, *min..=*max, cell)).collect(),
        _ => return None,
    })
}

/// Admit the cells of an array as the `Seq` that stores them. Only a sequence
/// numbers the element that it refuses.
fn admit_cells(
    storage: &Layout<'_>,
    cells: &Value,
    args: &mut Vec<u64>,
    spans: &mut Inputs,
) -> Result<(), String> {
    admit_value(storage, cells, args, spans).map_err(|why| {
        why.split_once(": ")
            .map_or(why.clone(), |(_, why)| why.into())
    })
}

/// The shape of an array, whose cells are added in row-major order. After a
/// refusal `cells` holds those that the interpreter has already decoded.
fn walk_axes<'v>(
    extents: &[Option<u64>],
    value: &'v Value,
    cells: &mut Vec<&'v Value>,
) -> Result<Vec<usize>, String> {
    let items = array_items(extents[0], value)?;
    let mut shape = vec![items.len()];
    if extents.len() == 1 {
        cells.extend(items);
    } else {
        let mut shapes = Vec::with_capacity(items.len());
        for item in items {
            shapes.push(walk_axes(&extents[1..], item, cells)?);
        }
        if let Some((first, rest)) = shapes.split_first() {
            if let Some(at) = rest.iter().position(|shape| shape != first) {
                let (at, other) = (at + 2, &rest[at]);
                return Err(format!(
                    "element {at} has shape {other:?}; expected {first:?}"
                ));
            }
            shape.extend(first);
        } else {
            for extent in &extents[1..] {
                let known = extent.ok_or("empty collection needs a known element shape")?;
                shape.push(known as usize);
            }
        }
    }
    check_volume(&shape)?;
    Ok(shape)
}

/// Refuse an array with more cells than the interpreter admits. It counts them
/// after it has read them, so a bad item is reported first.
fn check_volume(shape: &[usize]) -> Result<(), String> {
    use super::arrays::array_view::{ViewError, element_count};
    element_count(shape).map(drop).map_err(|error| match error {
        // The interpreter's words, which differ from those of an array program.
        ViewError::Overflow => "array element count overflow".into(),
        error => error.to_string(),
    })
}

/// Append the lanes of one argument. An absent alternative has zero words,
/// which are also the empty loan of every buffer.
fn admit_value(
    layout: &Layout<'_>,
    value: &Value,
    args: &mut Vec<u64>,
    spans: &mut Inputs,
) -> Result<(), String> {
    let (name, layout) = typed(layout);
    let expected = || format!("expected {name}");
    let absent = |layout: &Layout<'_>, args: &mut Vec<u64>| {
        args.resize(args.len() + layout.words(), 0);
    };
    match (layout, value) {
        (Layout::Leaf(kind), value) => admit(*kind, value, args, spans)?,
        (Layout::Unit, Value::Null) => {}
        (Layout::Range(min, max), value) => {
            args.push(bounded(name, *min..=*max, value)? as u64);
        }
        (Layout::Vector(extent), value) => {
            let items = array_items(*extent, value)?;
            let words = items.iter().map(integer).collect::<Result<Vec<_>, _>>()?;
            check_volume(&[words.len()])?;
            args.extend([words.as_ptr() as u64, words.len() as u64]);
            spans.push(Input::Words(words));
        }
        (Layout::Array(extents, storage), value) => {
            let extents: Vec<_> = extents.iter().map(fixed_extent).collect();
            let mut admit_words = |words: Vec<i64>, args: &mut Vec<u64>| {
                args.extend([words.as_ptr() as u64, words.len() as u64]);
                spans.push(Input::Words(words));
            };
            if let [extent] = extents[..] {
                let items = array_items(extent, value)?;
                match admit_integers(storage, items.iter()) {
                    Some(words) => admit_words(words?, args),
                    None => admit_cells(storage, value, args, spans)?,
                }
                check_volume(&[items.len()])?;
            } else {
                let mut cells = Vec::new();
                let shape = walk_axes(&extents, value, &mut cells);
                // A bad cell that the walk has met comes before what ended it.
                if let Some(words) = admit_integers(storage, cells.iter().copied()) {
                    admit_words(words?, args);
                } else {
                    let cells = Value::Array(cells.into_iter().cloned().collect());
                    admit_cells(storage, &cells, args, spans)?;
                }
                args.extend(shape?.iter().map(|&extent| extent as u64));
            }
        }
        (Layout::Tuple(layouts), Value::Array(items)) if layouts.len() == items.len() => {
            for (i, (layout, item)) in layouts.iter().zip(items).enumerate() {
                admit_value(layout, item, args, spans)
                    .map_err(|why| format!("member {}: {why}", i + 1))?;
            }
        }
        (Layout::Record(layouts), Value::Object(fields)) if layouts.len() == fields.len() => {
            for (name, layout) in layouts {
                let item = fields.get(name.as_ref()).ok_or_else(expected)?;
                admit_value(layout, item, args, spans)
                    .map_err(|why| format!("field {name}: {why}"))?;
            }
        }
        (Layout::Option(layout), Value::Null) => {
            args.push(0);
            absent(layout, args);
        }
        (Layout::Option(layout), Value::Object(fields)) if fields.len() == 1 => {
            let item = fields.get("some").ok_or_else(expected)?;
            args.push(1);
            admit_value(layout, item, args, spans)?;
        }
        (Layout::Result(cases), Value::Object(fields)) if fields.len() == 1 => {
            let [ok, error] = cases.as_ref();
            if let Some(item) = fields.get("ok") {
                args.push(0);
                admit_value(ok, item, args, spans)?;
                absent(error, args);
            } else {
                let item = fields.get("err").ok_or_else(expected)?;
                args.push(1);
                absent(ok, args);
                admit_value(error, item, args, spans)?;
            }
        }
        (Layout::Collection(container, item), value) => {
            admit_collection(*container, item, value, args, spans, expected)?;
        }
        (Layout::Variant(_) | Layout::Boxed(_), _) => {
            return Err(format!(
                "{name} must be constructed inside a Tessera program"
            ));
        }
        _ => return Err(expected()),
    }
    Ok(())
}

fn admit(kind: Kind, value: &Value, args: &mut Vec<u64>, spans: &mut Inputs) -> Result<(), String> {
    let expected = || {
        if kind == Kind::Scalar(wire::Kind::I64) && beyond_word(value) {
            return "expected a whole number of at most 64 bits".into();
        }
        format!("expected {}", kind.stock_name())
    };
    match kind {
        Kind::Scalar(wire::Kind::String) => {
            let text = value.as_str().ok_or_else(expected)?;
            args.extend([text.as_ptr() as u64, text.len() as u64]);
        }
        Kind::Rune => args.push(match cell(RowField::Rune, value)? {
            Cell::Word(rune) => rune as u64,
            _ => return Err(expected()),
        }),
        Kind::Bytes => {
            let byte = |item: &Value| u8::try_from(item.as_u64()?).ok();
            let items = value.as_array().ok_or_else(expected)?;
            let bytes: Option<Vec<_>> = items.iter().map(byte).collect();
            let bytes = bytes.ok_or_else(expected)?;
            args.extend([bytes.as_ptr() as u64, bytes.len() as u64]);
            spans.push(Input::Bytes(bytes));
        }
        Kind::Key => {
            let key = keys::read(value).ok_or_else(expected)?;
            args.extend([key.as_ptr() as u64, key.len() as u64]);
            spans.push(Input::Bytes(key));
        }
        Kind::Utf8Error => {
            let name = kind.stock_name();
            return Err(format!(
                "{name} must be constructed inside a Tessera program"
            ));
        }
        Kind::Timestamp | Kind::Duration => {
            args.push(value.as_i64().ok_or_else(expected)? as u64);
        }
        Kind::Instant => return Err("instants cannot be supplied as external arguments".into()),
        Kind::Rows(container, key, item) => {
            let block = admit_rows(container, key, item, value).ok_or_else(expected)??;
            args.extend(block.handle());
            spans.push(Input::Rows(block));
        }
        Kind::Scalar(kind) => {
            if !value.is_number() && !value.is_boolean() {
                return Err(expected());
            }
            args.push(parse(kind, &value.to_string()).map_err(|_| expected())?);
        }
        _ => {
            let input = value.as_array().ok_or_else(expected)?;
            let mut words = Vec::new();
            for (i, item) in input.iter().enumerate() {
                let at = i + 1;
                match kind {
                    Kind::Pairs => {
                        let item = pair(item, || format!("element {at}: expected (Int, Int)"))?;
                        words.push(
                            integer(&item[0])
                                .map_err(|why| format!("element {at}: member 1: {why}"))?,
                        );
                        words.push(
                            integer(&item[1])
                                .map_err(|why| format!("element {at}: member 2: {why}"))?,
                        );
                    }
                    Kind::Mask => words.push(
                        item.as_bool()
                            .ok_or_else(|| format!("element {at}: expected Bool"))?
                            .into(),
                    ),
                    _ => words.push(integer(item).map_err(|why| format!("element {at}: {why}"))?),
                }
            }
            args.extend([words.as_ptr() as u64, words.len() as u64]);
            spans.push(Input::Words(words));
        }
    }
    Ok(())
}

#[cfg_attr(not(feature = "ordered-provider"), allow(dead_code))]
pub(super) fn diagnostic(
    metadata: &Metadata<'static>,
    failure: [u64; FAILURE_WORDS],
) -> Result<Rejection<'static>, Failure<'static>> {
    let site = metadata
        .site(failure[0] as usize)
        .ok_or_else(|| Failure::internal("native kernel returned an unknown failure site"))?;
    let invalid = || Failure::internal("native kernel returned an invalid failure lane");
    let count = usize::try_from(failure[1]).map_err(|_| invalid())?;
    let (lanes, rest) = failure[2..].split_at_checked(count).ok_or_else(invalid)?;
    if rest.iter().any(|&word| word != 0) {
        return Err(invalid());
    }
    if site.detail == Detail::Static && lanes.is_empty() {
        return Ok(Rejection::Static {
            message: site.message,
            json: site.json,
        });
    }
    let message = site.complete(lanes).ok_or_else(invalid)?;
    if site.detail == Detail::Elements {
        let json = super::flat_wire::fill(site.json, lanes).ok_or_else(invalid)?;
        return Ok(Rejection::Formatted { message, json });
    }
    let mut record: serde_json::Map<String, Value> = serde_json::from_str(site.json)
        .map_err(|_| Failure::internal("invalid native failure metadata"))?;
    record.insert("message".into(), Value::String(message.clone()));
    Ok(Rejection::Formatted {
        message,
        json: Value::Object(record).to_string(),
    })
}

struct Owner([u64; 2]);

impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            sequence_i64_v1::nc_seq_i64_release_v1(
                self.0.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
    }
}

impl Owner {
    /// Take the independent span a successful kernel returned, unless its
    /// words cannot describe one.
    fn admit([address, count]: [u64; 2]) -> Option<Self> {
        let bytes = count.checked_mul(8)?;
        let valid = bytes <= isize::MAX as u64
            && address.checked_add(bytes).is_some()
            && if count == 0 {
                address == 0
            } else {
                address != 0 && address % 8 == 0
            };
        // Construct lazily: dropping a rejected owner would free its words.
        valid.then(|| Self([address, count]))
    }

    fn words(&self) -> &[i64] {
        span(self.0)
    }
}

fn span<'a>([address, count]: [u64; 2]) -> &'a [i64] {
    if count == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const i64, count as usize) }
    }
}

fn single(kind: Kind, result: [u64; 2]) -> Option<String> {
    match kind {
        Kind::Scalar(wire::Kind::String) => TextOwner::admit(result)?.format(),
        Kind::Bytes => Some(format!("{:?}", text_bytes(BytesOwner::admit(result)?.0))),
        Kind::Key => keys::print(text_bytes(BytesOwner::admit(result)?.0)),
        Kind::Rune => format_rune(result[0]),
        Kind::Utf8Error => Some(format_utf8_error(result[0])),
        Kind::Timestamp | Kind::Duration | Kind::Instant => Some(format_time(kind, result[0])),
        Kind::Rows(container, key, value) => {
            let block = rows_owner(container, key, value, result)?;
            format_rows(container, key, value, block.rows())
        }
        Kind::Scalar(kind) => format_result(kind, result[0]),
        Kind::OptionalInt => match result {
            [0, 0] => Some("None".into()),
            [1, value] => Some(format!("Some({})", value as i64)),
            _ => None,
        },
        kind => format_span(kind, Owner::admit(result)?.words()),
    }
}

/// An independent owner of bytes returned by a successful kernel.
struct BytesOwner([u64; 2]);

impl Drop for BytesOwner {
    fn drop(&mut self) {
        unsafe { bytes_v1::nc_bytes_release_v1(self.0.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
    }
}

/// An independent owner of UTF-8 returned by a successful kernel.
struct TextOwner([u64; 2]);

impl Drop for TextOwner {
    fn drop(&mut self) {
        unsafe { utf8_v1::nc_utf8_release_v1(self.0.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
    }
}

impl TextOwner {
    fn admit(words: [u64; 2]) -> Option<Self> {
        admissible(words).then(|| Self(words))
    }

    fn format(&self) -> Option<String> {
        format_text(self.0)
    }
}

impl BytesOwner {
    fn admit(words: [u64; 2]) -> Option<Self> {
        admissible(words).then(|| Self(words))
    }
}

/// Whether words can be the handle of an owner of text or bytes.
fn admissible([address, bytes]: [u64; 2]) -> bool {
    (address == 0) == (bytes == 0)
        && bytes <= isize::MAX as u64
        && address.checked_add(bytes).is_some()
}

fn text_bytes<'a>([address, bytes]: [u64; 2]) -> &'a [u8] {
    if bytes == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(address as *const u8, bytes as usize) }
    }
}

fn format_text(words: [u64; 2]) -> Option<String> {
    let text = str::from_utf8(text_bytes(words)).ok()?;
    Some(format!("{text:?}"))
}

fn rows_owner(
    container: Container,
    key: RowField,
    value: Option<RowField>,
    words: [u64; 2],
) -> Option<Block> {
    // The verified entry returns independent owners of this schema.
    let table = container != Container::Sequence;
    unsafe { Block::admit(schema(key, value), table, words) }
}

fn format_rune(word: u64) -> Option<String> {
    let rune = char::from_u32(u32::try_from(word).ok()?)?;
    Some(format!("{rune:?}"))
}

fn format_utf8_error(offset: u64) -> String {
    format!("Utf8Error(byteOffset: {offset})")
}

fn format_time(kind: Kind, nanos: u64) -> String {
    match kind {
        Kind::Instant => "Instant".into(),
        kind => format!("{}({}ns)", kind.stock_name(), nanos as i64),
    }
}

fn format_cell(rows: Rows<'_>, row: usize, at: usize, field: RowField) -> Option<String> {
    match (field, rows.cell(row, at)?) {
        (RowField::Int, Cell::Word(word)) => Some(crate::large_v1::show(word)),
        (RowField::Rune, Cell::Word(word)) => format_rune(word as u64),
        (RowField::String, Cell::Text(text)) => Some(format!("{text:?}")),
        _ => None,
    }
}

fn format_rows(
    container: Container,
    key: RowField,
    value: Option<RowField>,
    rows: Rows<'_>,
) -> Option<String> {
    let format = |row, at, field| format_cell(rows, row, at, field);
    let mut out = String::from(match container {
        Container::Sequence => "[",
        Container::Map => "Map [",
        Container::Set => "Set [",
    });
    for row in 0..rows.len() {
        if row > 0 {
            out.push_str(", ");
        }
        let key = format(row, 0, key)?;
        if let Some(value) = value {
            write!(out, "({key}, {})", format(row, 1, value)?).unwrap();
        } else {
            out.push_str(&key);
        }
    }
    out.push(']');
    Some(out)
}

/// One lane of a value: a scalar word, or a buffer. The lanes of a result own
/// their buffers, and the lanes of a row borrow theirs from the collection.
enum Leaf {
    Word(u64),
    Text([u64; 2]),
    Span([u64; 2]),
    Rows([u64; 2]),
    /// A value named by a word, unless the word was invalid.
    Shown(Option<String>),
    /// Words that cannot describe an owner.
    Invalid,
}

#[allow(dead_code)] // Held only until the value is formatted.
enum Held {
    Span(Owner),
    Text(TextOwner),
    Bytes(BytesOwner),
    Rows(Block),
}

impl Leaf {
    fn format(&self, kind: Kind) -> Option<String> {
        match (self, kind) {
            (Self::Word(word), Kind::Scalar(kind)) => format_result(kind, *word),
            (Self::Word(word), Kind::Rune) => format_rune(*word),
            (Self::Word(word), Kind::Utf8Error) => Some(format_utf8_error(*word)),
            (Self::Word(word), Kind::Timestamp | Kind::Duration | Kind::Instant) => {
                Some(format_time(kind, *word))
            }
            (Self::Text(words), Kind::STRING) => format_text(*words),
            (Self::Text(words), Kind::Bytes) => Some(format!("{:?}", text_bytes(*words))),
            (Self::Text(words), Kind::Key) => keys::print(text_bytes(*words)),
            (Self::Shown(text), _) => text.clone(),
            (Self::Rows([address, count]), Kind::Rows(container, key, value)) => {
                let rows = unsafe { Rows::read(*address, *count) };
                format_rows(container, key, value, rows)
            }
            (Self::Span(words), Kind::Sequence | Kind::Pairs | Kind::Mask) => {
                format_span(kind, span(*words))
            }
            _ => None,
        }
    }

    /// Append [`Self::format`], for the most common kinds without a text of
    /// their own.
    fn write(&self, kind: Kind, out: &mut String) -> Option<()> {
        match (self, kind) {
            (Self::Word(word), Kind::Scalar(wire::Kind::I64)) => {
                write!(out, "{}", crate::large_v1::show(*word as i64)).unwrap();
            }
            (Self::Text(words), Kind::STRING) => {
                write!(out, "{:?}", str::from_utf8(text_bytes(*words)).ok()?).unwrap();
            }
            _ => out.push_str(&self.format(kind)?),
        }
        Some(())
    }

    /// Padding of an absent payload: a zero word or an empty buffer.
    fn inert(&self) -> bool {
        match self {
            Self::Word(word) => *word == 0,
            Self::Text(words) | Self::Span(words) | Self::Rows(words) => *words == [0, 0],
            Self::Shown(_) | Self::Invalid => false,
        }
    }
}

/// Take ownership of every span before formatting any field, so dropping the
/// leaves releases each one once even if a later field is malformed.
fn structured(output: &Output<'_>, result: &[u64], show: Show<'_>) -> Option<String> {
    let mut kinds = Vec::new();
    for value in output.values() {
        value.lanes(&mut |kind| kinds.push(kind));
    }
    let mut words = result.iter().copied();
    let mut addresses = HashSet::new();
    let mut leaves = Vec::with_capacity(kinds.len());
    let mut held = Vec::new();
    for kind in &kinds {
        let word = words.next()?;
        let Some(kind) = kind.filter(|kind| kind.words() == 2) else {
            leaves.push(match kind.filter(|kind| kind.needs_host() && word != 0) {
                Some(kind) => Leaf::Shown(show(kind, word)),
                None => Leaf::Word(word),
            });
            continue;
        };
        let count = words.next()?;
        // Two fields never share one owner. A box counts its owners.
        let distinct = count == 0 || kind == Kind::Boxed || addresses.insert(word);
        let handle = distinct.then_some([word, count]);
        let mut hold = |owner: Option<Held>| {
            owner.map_or(Leaf::Invalid, |owner| {
                let leaf = match &owner {
                    Held::Rows(block) => Leaf::Rows(block.handle()),
                    Held::Text(text) => Leaf::Text(text.0),
                    Held::Bytes(bytes) => Leaf::Text(bytes.0),
                    Held::Span(span) => Leaf::Span(span.0),
                };
                held.push(owner);
                leaf
            })
        };
        leaves.push(match kind {
            Kind::Rows(container, key, value) => hold(
                handle
                    .and_then(|words| rows_owner(container, key, value, words))
                    .map(Held::Rows),
            ),
            Kind::Nested(table) => hold(
                handle
                    .and_then(|words| unsafe { Block::admit(0, table, words) })
                    .map(Held::Rows),
            ),
            Kind::Boxed => hold(
                handle
                    .and_then(|words| unsafe { Block::admit(0, false, words) })
                    .map(Held::Rows),
            ),
            Kind::STRING => hold(handle.and_then(TextOwner::admit).map(Held::Text)),
            Kind::Bytes | Kind::Key => hold(handle.and_then(BytesOwner::admit).map(Held::Bytes)),
            _ => hold(handle.and_then(Owner::admit).map(Held::Span)),
        });
    }
    let mut leaves = leaves.as_slice();
    let mut out = String::new();
    if let Output::Record(fields) = output {
        for (i, (name, value)) in fields.iter().enumerate() {
            let separator = if i == 0 { "" } else { ", " };
            write!(out, "{separator}{name}: ").unwrap();
            write_value(value, &mut leaves, show, &mut out)?;
        }
    } else {
        out.push_str("result: ");
        write_value(output.values().next()?, &mut leaves, show, &mut out)?;
    }
    Some(out)
}

/// The text of a value that only the host can read.
type Show<'s> = &'s dyn Fn(Kind, u64) -> Option<String>;

/// The variants around a layout, from the outermost one.
type Scope<'a> = Vec<&'a Layout<'a>>;

/// How many collections and boxes inside each other are written by recursion.
/// The depth of a value may be anything, but a task has a small stack.
const NESTING: usize = 16;

/// A collection or box whose text is still missing, because it lies deeper.
struct Pending<'a> {
    /// Where its text goes, in the text of what holds it.
    at: usize,
    layout: &'a Layout<'a>,
    rows: [u64; 2],
    scope: Scope<'a>,
}

/// The text of a value, without that of what is [`Pending`].
#[derive(Default)]
struct Text<'a> {
    text: String,
    pending: Vec<Pending<'a>>,
    /// The collections and boxes around the end of the text.
    nesting: usize,
}

impl std::ops::Deref for Text<'_> {
    type Target = String;

    fn deref(&self) -> &String {
        &self.text
    }
}

impl std::ops::DerefMut for Text<'_> {
    fn deref_mut(&mut self) -> &mut String {
        &mut self.text
    }
}

/// Append the text of a value. Its depth costs no stack.
fn write_value<'a>(
    layout: &'a Layout<'a>,
    leaves: &mut &[Leaf],
    show: Show<'_>,
    out: &mut String,
) -> Option<()> {
    let mut text = Text::default();
    render(layout, leaves, show, &mut Vec::new(), &mut text)?;
    if text.pending.is_empty() {
        out.push_str(&text);
        return Some(());
    }
    // Each text with what is left of it: its start, and what is pending from
    // the last.
    let mut open = Vec::new();
    let enter = |mut text: Text<'a>, open: &mut Vec<_>| {
        text.pending.reverse();
        open.push((text, 0));
    };
    enter(text, &mut open);
    while let Some((text, from)) = open.last_mut() {
        let Some(next) = text.pending.pop() else {
            out.push_str(&text.text[*from..]);
            open.pop();
            continue;
        };
        out.push_str(&text.text[*from..next.at]);
        *from = next.at;
        // A text that has ended needs no place while the last part is written.
        if text.pending.is_empty() && *from == text.text.len() {
            open.pop();
        }
        let (mut scope, mut inner) = (next.scope, Text::default());
        let rows = [Leaf::Rows(next.rows)];
        render(next.layout, &mut &rows[..], show, &mut scope, &mut inner)?;
        enter(inner, &mut open);
    }
    Some(())
}

/// The variant that a recursive reference names.
fn recursive<'a>(up: usize, scope: &[&'a Layout<'a>]) -> Option<(usize, &'a Layout<'a>)> {
    let at = scope.len().checked_sub(up + 1)?;
    Some((at, scope[at]))
}

/// The number of lanes of a layout, whose references `scope` resolves.
fn lane_count(layout: &Layout<'_>, scope: &Scope<'_>) -> Option<usize> {
    let mut count = 0;
    match layout {
        Layout::Recursive(up) => recursive(*up, scope)?.1.lanes(&mut |_| count += 1),
        Layout::Tuple(items) => {
            for item in items {
                count += lane_count(item, scope)?;
            }
        }
        Layout::Record(fields) => {
            for (_, item) in fields {
                count += lane_count(item, scope)?;
            }
        }
        Layout::Option(item) => count = 1 + lane_count(item, scope)?,
        Layout::Result(cases) => {
            count = 1 + lane_count(&cases[0], scope)? + lane_count(&cases[1], scope)?;
        }
        Layout::Typed(_, layout) => count = lane_count(layout, scope)?,
        // The lanes of a nested variant hold no reference to an outer one
        // outside a collection.
        layout => layout.lanes(&mut |_| count += 1),
    }
    Some(count)
}

/// Consume the lanes of an alternative that the tag did not select.
fn absent(layout: &Layout<'_>, leaves: &mut &[Leaf], scope: &Scope<'_>) -> Option<()> {
    let count = lane_count(layout, scope)?;
    let (lanes, rest) = leaves.split_at_checked(count)?;
    *leaves = rest;
    lanes.iter().all(Leaf::inert).then_some(())
}

fn next<'a>(leaves: &mut &'a [Leaf]) -> Option<&'a Leaf> {
    let (leaf, rest) = leaves.split_first()?;
    *leaves = rest;
    Some(leaf)
}

/// Render the interpreter's text of one value. Every inactive lane must be
/// inert; the leaves keep their owners until all of them are formatted.
fn render<'a>(
    layout: &'a Layout<'a>,
    leaves: &mut &[Leaf],
    show: Show<'_>,
    scope: &mut Scope<'a>,
    out: &mut Text<'a>,
) -> Option<()> {
    let tag = |leaves: &mut &[Leaf]| match next(leaves)? {
        Leaf::Word(tag) => usize::try_from(*tag).ok(),
        _ => None,
    };
    match layout {
        Layout::Unit => out.push_str("()"),
        Layout::Leaf(kind) => next(leaves)?.write(*kind, out)?,
        Layout::Range(..) => {
            out.push_str(&next(leaves)?.format(Kind::Scalar(wire::Kind::I64))?);
        }
        Layout::Vector(_) | Layout::Named(_) => {
            out.push_str(&next(leaves)?.format(Kind::Sequence)?)
        }
        Layout::Array(extents, storage) if extents.len() > 1 => {
            let cells = next(leaves)?;
            let mut shape = Vec::with_capacity(extents.len());
            for _ in extents {
                shape.push(tag(leaves)?);
            }
            let (count, cell) = cells_of(storage, cells)?;
            // The bound also limits the empty rows that follow.
            let counted = super::arrays::array_view::element_count(&shape).ok()?;
            if counted != count {
                return None;
            }
            render_axes(&shape, &mut 0, &cell, out)?;
        }
        Layout::Typed(_, layout) | Layout::Array(_, layout) => {
            render(layout, leaves, show, scope, out)?;
        }
        Layout::Tuple(items) => {
            out.push('(');
            render_list(items, leaves, show, scope, out)?;
            out.push_str(if items.len() == 1 { ",)" } else { ")" });
        }
        Layout::Record(fields) => {
            out.push('⟨');
            for (i, (name, field)) in fields.iter().enumerate() {
                out.push_str(if i == 0 { "" } else { " ∥ " });
                out.push_str(name);
                out.push_str(": ");
                render(field, leaves, show, scope, out)?;
            }
            out.push('⟩');
        }
        Layout::Option(item) => match tag(leaves)? {
            0 => {
                absent(item, leaves, scope)?;
                out.push_str("None");
            }
            1 => {
                out.push_str("Some(");
                render(item, leaves, show, scope, out)?;
                out.push(')');
            }
            _ => return None,
        },
        Layout::Result(cases) => {
            let selected = tag(leaves)?;
            if selected > 1 {
                return None;
            }
            for (i, (case, name)) in cases.iter().zip(["Ok(", "Err("]).enumerate() {
                if i == selected {
                    out.push_str(name);
                    render(case, leaves, show, scope, out)?;
                    out.push(')');
                } else {
                    absent(case, leaves, scope)?;
                }
            }
        }
        Layout::Variant(cases) => {
            let selected = tag(leaves)?;
            if selected >= cases.len() {
                return None;
            }
            scope.push(layout);
            for (i, case) in cases.iter().enumerate() {
                if i != selected {
                    for field in &case.fields {
                        absent(field, leaves, scope)?;
                    }
                } else if case.opaque {
                    // Read the hidden fields, but publish only the type.
                    let mut hidden = Text {
                        nesting: out.nesting,
                        ..Text::default()
                    };
                    render_list(&case.fields, leaves, show, scope, &mut hidden)?;
                    write!(out, "<opaque {}>", case.name).unwrap();
                } else {
                    // The text of a member's box stands for its case.
                    let named = !case.name.is_empty();
                    if named {
                        out.push_str(&case.name);
                        out.push('(');
                    }
                    render_list(&case.fields, leaves, show, scope, out)?;
                    if named {
                        out.push(')');
                    }
                }
            }
            scope.pop();
        }
        Layout::Recursive(up) => {
            // The variant sees only the variants around it.
            let (at, layout) = recursive(*up, scope)?;
            let inner = scope.split_off(at);
            render(layout, leaves, show, scope, out)?;
            scope.extend(inner);
        }
        Layout::Boxed(_) | Layout::Collection(..) => {
            let Leaf::Rows(rows) = *next(leaves)? else {
                return None;
            };
            if out.nesting == NESTING {
                out.pending.push(Pending {
                    at: out.text.len(),
                    layout,
                    rows,
                    scope: scope.clone(),
                });
                return Some(());
            }
            out.nesting += 1;
            render_rows(layout, rows, show, scope, out)?;
            out.nesting -= 1;
        }
    }
    Some(())
}

/// Render a nested collection, or the value in a box.
fn render_rows<'a>(
    layout: &'a Layout<'a>,
    [address, count]: [u64; 2],
    show: Show<'_>,
    scope: &mut Scope<'a>,
    out: &mut Text<'a>,
) -> Option<()> {
    let rows = unsafe { Rows::read(address, count) };
    let (container, item) = match layout {
        Layout::Boxed(variant) if rows.len() == 1 => {
            return render_row(variant, rows, 0, show, scope, out);
        }
        Layout::Collection(container, item) => (container, item),
        _ => return None,
    };
    out.push_str(match container {
        Container::Sequence => "[",
        Container::Map => "Map [",
        Container::Set => "Set [",
    });
    for row in 0..rows.len() {
        if row > 0 {
            out.push_str(", ");
        }
        render_row(item, rows, row, show, scope, out)?;
    }
    out.push(']');
    Some(())
}

/// Render one row of a nested collection or box.
fn render_row<'a>(
    item: &'a Layout<'a>,
    rows: Rows<'_>,
    row: usize,
    show: Show<'_>,
    scope: &mut Scope<'a>,
    out: &mut Text<'a>,
) -> Option<()> {
    let lanes = row_leaves(rows, row, show);
    let mut lanes = lanes.as_slice();
    render(item, &mut lanes, show, scope, out)?;
    lanes.is_empty().then_some(())
}

/// One copy for its three callers, because every launcher with collections has it.
#[inline(never)]
fn row_leaves(rows: Rows<'_>, row: usize, show: Show<'_>) -> Vec<Leaf> {
    rows.lanes(row)
        .map(|(kind, words)| match kind {
            rows_v1::STRING | rows_v1::BYTES => Leaf::Text(words),
            rows_v1::SPAN => Leaf::Span(words),
            rows_v1::SEQUENCE | rows_v1::INDEXED => Leaf::Rows(words),
            rows_v1::BOX | rows_v1::SHARED | rows_v1::SHARED_INDEXED => Leaf::Rows(words),
            rows_v1::ERROR if words[0] != 0 => Leaf::Shown(show(Kind::IoError, words[0])),
            _ => Leaf::Word(words[0]),
        })
        .collect()
}

/// The layout that a constant of the program describes, decoded once. A program
/// has few of them, and they stay until it ends.
pub(super) fn known_layout(text: &str) -> Option<&'static Layout<'static>> {
    type Known = (*const str, &'static str, &'static Layout<'static>);
    thread_local! {
        static KNOWN: RefCell<Vec<Known>> = const { RefCell::new(Vec::new()) };
    }
    KNOWN.with_borrow_mut(|known| {
        let at = known.iter().position(|(at, ..)| ptr::eq(*at, text));
        if let Some(at) = at {
            let (_, same, layout) = known[at];
            if same == text {
                return Some(layout);
            }
            // Another program is at the address of an earlier one.
            known.swap_remove(at);
        }
        let layout = Layout::read(Layout::text_bytes(text)?.leak())?;
        let layout: &'static _ = Box::leak(Box::new(layout));
        known.push((text, String::from(text).leak(), layout));
        Some(layout)
    })
}

/// The text of the value in the only row, whose layout is a constant of the
/// program. A value without lanes has a row with one zero word.
pub(super) fn show_value(rows: Rows<'_>, layout: &str, show: Show<'_>) -> Option<String> {
    let layout = known_layout(layout)?;
    let leaves = row_leaves(rows, 0, show);
    let mut lanes = leaves.as_slice();
    let mut out = String::new();
    write_value(layout, &mut lanes, show, &mut out)?;
    (lanes.is_empty() || layout.words() == 0).then_some(out)
}

/// The JSON of a number with a fraction or of a random key, for `sorted_v1.rs`.
pub(super) fn serde_text(kind: Kind, words: [u64; 2]) -> Option<String> {
    let value = match kind {
        // Adding zero makes the negative zero positive.
        Kind::Scalar(wire::Kind::F64) => Value::from(f64::from_bits(words[0]) + 0.0),
        Kind::Scalar(wire::Kind::F32) => Value::from(f32::from_bits(words[0] as u32) + 0.0),
        // Printed in the order of the type, and here by name.
        Kind::Key => serde_json::from_str(&keys::print(text_bytes(words))?).ok()?,
        _ => return None,
    };
    Some(value.to_string())
}

/// `(address, bytes, refused)`: the text of a value in a row of its own.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nc_rows_show_v1(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
    let [address, count, layout, bytes] = unsafe { args.cast::<[u64; 4]>().read() };
    let rows = unsafe { Rows::read(address, count) };
    let layout = str::from_utf8(text_bytes([layout, bytes])).ok();
    let text = layout.and_then(|layout| show_value(rows, layout, &|_, _| None));
    let owned = text.and_then(|text| bytes_v1::own_text(text.into()));
    let [address, count] = owned.unwrap_or_default();
    let result = [address, count, owned.is_none().into()];
    unsafe { out.cast::<[u64; 3]>().write(result) };
    0
}

/// Writes one cell of an array.
type WriteCell<'a> = Box<dyn Fn(usize, &mut String) -> Option<()> + 'a>;

/// The number of cells in the storage of an array, and how to write each.
fn cells_of<'a>(storage: &'a Layout<'a>, cells: &'a Leaf) -> Option<(usize, WriteCell<'a>)> {
    match (storage, cells) {
        (Layout::Leaf(kind @ (Kind::Sequence | Kind::Mask)), Leaf::Span(words)) => {
            let words = span(*words);
            let write = move |at, out: &mut String| write_word(*kind, words[at], out);
            Some((words.len(), Box::new(write)))
        }
        (
            Layout::Leaf(Kind::Rows(Container::Sequence, field, None)),
            Leaf::Rows([address, count]),
        ) => {
            let rows = unsafe { Rows::read(*address, *count) };
            let write = move |at, out: &mut String| {
                out.push_str(&format_cell(rows, at, 0, *field)?);
                Some(())
            };
            Some((rows.len(), Box::new(write)))
        }
        (Layout::Collection(Container::Sequence, item), Leaf::Rows([address, count])) => {
            let rows = unsafe { Rows::read(*address, *count) };
            // The cells are numbers, which need no host.
            let write = move |at, out: &mut String| {
                // Nothing is pending in a number.
                let mut text = Text::default();
                render_row(item, rows, at, &|_, _| None, &mut Vec::new(), &mut text)?;
                out.push_str(&text);
                Some(())
            };
            Some((rows.len(), Box::new(write)))
        }
        _ => None,
    }
}

/// Render the cells from `at` as nested lists of this shape.
fn render_axes(
    shape: &[usize],
    at: &mut usize,
    cell: &WriteCell<'_>,
    out: &mut String,
) -> Option<()> {
    let Some((&extent, inner)) = shape.split_first() else {
        cell(*at, out)?;
        *at += 1;
        return Some(());
    };
    out.push('[');
    for item in 0..extent {
        if item > 0 {
            out.push_str(", ");
        }
        render_axes(inner, at, cell, out)?;
    }
    out.push(']');
    Some(())
}

fn render_list<'a>(
    layouts: &'a [Layout<'a>],
    leaves: &mut &[Leaf],
    show: Show<'_>,
    scope: &mut Scope<'a>,
    out: &mut Text<'a>,
) -> Option<()> {
    for (i, layout) in layouts.iter().enumerate() {
        if i != 0 {
            out.push_str(", ");
        }
        render(layout, leaves, show, scope, out)?;
    }
    Some(())
}

fn format_span(kind: Kind, words: &[i64]) -> Option<String> {
    if kind.pairs() && words.len() % 2 != 0 {
        return None;
    }
    let mut out = String::from("[");
    for (i, entry) in words
        .chunks_exact(if kind.pairs() { 2 } else { 1 })
        .enumerate()
    {
        if i > 0 {
            out.push_str(", ");
        }
        if let [key, value] = entry {
            write!(out, "({}, {})", crate::large_v1::show(*key), crate::large_v1::show(*value)).unwrap();
        } else {
            write_word(kind, entry[0], &mut out)?;
        }
    }
    out.push(']');
    Some(out)
}

/// One item of a span of Int or Bool.
fn write_word(kind: Kind, word: i64, out: &mut String) -> Option<()> {
    match (kind, word) {
        (Kind::Mask, 0) => out.push_str("false"),
        (Kind::Mask, 1) => out.push_str("true"),
        (Kind::Mask, _) => return None,
        (Kind::Sequence, word) => out.push_str(&crate::large_v1::show(word)),
        (_, word) => write!(out, "{word}").unwrap(),
    }
    Some(())
}
