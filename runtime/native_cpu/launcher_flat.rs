//! Standalone admission, publication and dynamic bounds diagnostics for flat
//! collections. Kernel execution stays in the verified emitted object.
use super::{
    Failure, Options, Rejection,
    flat_wire::{Container, Detail, Kind, Metadata, Output, RowField, Value as Layout},
    format_result, parse, read_input,
    rows_v1::{Block, Cell},
    sequence_i64_v1, snapshot_unavailable, tessera_launcher_entry_v1, utf8_v1, wire,
};
use serde_json::Value;
use std::{alloc, collections::HashSet, fmt::Write as _, ptr, slice};

/// The invocation behind an entry with effects. It owns every value that the
/// entry's words only name.
#[cfg_attr(not(feature = "ordered-provider"), allow(dead_code))]
pub(super) trait Host {
    /// The hidden argument that follows the entry's own.
    fn context(&mut self) -> u64;

    /// Check that a successful entry left no failure or open scope.
    fn complete(&mut self) -> Result<(), Rejection<'static>>;

    /// Close open scopes after a checked failure at `site`, whose own
    /// diagnostic is `primary` unless an effect failed there.
    fn fail(&mut self, site: usize, primary: Rejection<'static>) -> Rejection<'static>;

    /// The text of a value that a word of the result names.
    fn show(&self, kind: Kind, word: u64) -> Option<String>;

    /// The failure of an entry that returned this I/O error.
    fn returned(&self, word: u64) -> Rejection<'static>;
}

pub(super) fn run(
    metadata: Metadata<'static>,
    options: Options<'_>,
    mut host: Option<&mut dyn Host>,
) -> Result<String, Rejection<'static>> {
    if options.snapshot.is_some() {
        return Err(snapshot_unavailable().into());
    }
    if options.dims.is_some() {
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
    let mut spans = Vec::new();
    let mut values = Vec::new();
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
        values = serde_json::from_str::<Vec<Value>>(&raw)
            .map_err(|error| precondition(format!("expected a JSON argument array: {error}")))?;
        arity(values.len())?;
        for (i, (layout, value)) in metadata.params.iter().zip(&values).enumerate() {
            admit_value(layout, value, &mut args, &mut spans)
                .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?;
        }
    } else {
        let words = raw.split_whitespace();
        arity(words.clone().count())?;
        for (i, (layout, word)) in metadata.params.iter().zip(words).enumerate() {
            admit_word(layout, word, &mut args)
                .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?;
        }
    }

    if let Some(host) = &mut host {
        args.push(host.context());
    }
    let mut result = vec![0; metadata.result.words()];
    // Range diagnostics use a second lane, the fourth word.
    let mut failure = [0; 4];
    // Verified word signature and disjoint result/failure buffers. The
    // parsed strings and canonical word spans stay live through the call.
    let status = unsafe {
        tessera_launcher_entry_v1(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr())
    };
    drop((values, spans));
    match status {
        0 => {
            if let Some(host) = &mut host {
                host.complete()?;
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
                return Err(Failure {
                    declaration: metadata.declaration,
                    ..Failure::new(
                        "returned_error",
                        "result",
                        format!("{}entry returned Err{error}", metadata.message_prefix),
                    )
                }
                .into());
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

fn integer(value: &Value) -> Result<i64, String> {
    value.as_i64().ok_or_else(|| "expected Int".into())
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
    cell.ok_or_else(|| format!("expected {}", field.stock_name()))
}

fn schema(key: RowField, value: Option<RowField>) -> u64 {
    key as u64 | value.map_or(0, |value| (value as u64) << 2)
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

/// Append the lanes of one argument. An absent alternative has zero words,
/// which are also the empty loan of every buffer.
fn admit_value(
    layout: &Layout<'_>,
    value: &Value,
    args: &mut Vec<u64>,
    spans: &mut Vec<Input>,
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
            let value = value.as_i64().filter(|value| (min..=max).contains(&value));
            args.push(value.ok_or_else(expected)? as u64);
        }
        (Layout::Vector(extent), value) => {
            let items = value
                .as_array()
                .ok_or("expected a JSON array for a dense axis")?;
            if let Some(extent) = extent
                && items.len() as u64 != *extent
            {
                return Err(format!(
                    "array extent {} does not match expected {extent}",
                    items.len()
                ));
            }
            let words = items.iter().map(integer).collect::<Result<Vec<_>, _>>()?;
            args.extend([words.as_ptr() as u64, words.len() as u64]);
            spans.push(Input::Words(words));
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
        (Layout::Variant(_), _) => {
            return Err(format!(
                "{name} must be constructed inside a Tessera program"
            ));
        }
        _ => return Err(expected()),
    }
    Ok(())
}

fn admit(
    kind: Kind,
    value: &Value,
    args: &mut Vec<u64>,
    spans: &mut Vec<Input>,
) -> Result<(), String> {
    let expected = || format!("expected {}", kind.stock_name());
    match kind {
        Kind::Scalar(wire::Kind::String) => {
            let text = value.as_str().ok_or_else(expected)?;
            args.extend([text.as_ptr() as u64, text.len() as u64]);
        }
        Kind::Rune => args.push(match cell(RowField::Rune, value)? {
            Cell::Word(rune) => rune as u64,
            Cell::Text(_) => return Err(expected()),
        }),
        Kind::Bytes => {
            let byte = |item: &Value| u8::try_from(item.as_u64()?).ok();
            let items = value.as_array().ok_or_else(expected)?;
            let bytes: Option<Vec<_>> = items.iter().map(byte).collect();
            let bytes = bytes.ok_or_else(expected)?;
            args.extend([bytes.as_ptr() as u64, bytes.len() as u64]);
            spans.push(Input::Bytes(bytes));
        }
        Kind::Utf8Error => {
            let name = kind.stock_name();
            return Err(format!(
                "{name} must be constructed inside a Tessera program"
            ));
        }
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
                    _ => words.push(integer(item).map_err(|why| format!("element {at}: {why}"))?),
                }
            }
            args.extend([words.as_ptr() as u64, words.len() as u64]);
            spans.push(Input::Words(words));
        }
    }
    Ok(())
}

fn diagnostic(
    metadata: &Metadata<'static>,
    failure: [u64; 4],
) -> Result<Rejection<'static>, Failure<'static>> {
    let site = metadata
        .site(failure[0] as usize)
        .ok_or_else(|| Failure::internal("native kernel returned an unknown failure site"))?;
    let invalid = || Failure::internal("native kernel returned an invalid failure lane");
    let lanes = match failure[1..] {
        [0, 0, 0] => &[][..],
        [1, _, 0] => &failure[2..3],
        [2, _, _] => &failure[2..],
        _ => return Err(invalid()),
    };
    if site.detail == Detail::Static && lanes.is_empty() {
        return Ok(Rejection::Static {
            message: site.message,
            json: site.json,
        });
    }
    let detail = site.detail.message(lanes).ok_or_else(invalid)?;
    let message = format!("{}{detail}", site.message);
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
        let [address, count] = self.0;
        if count == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(address as *const i64, count as usize) }
        }
    }
}

fn single(kind: Kind, result: [u64; 2]) -> Option<String> {
    match kind {
        Kind::Scalar(wire::Kind::String) => TextOwner::admit(result)?.format(),
        Kind::Bytes => Some(format!("{:?}", TextOwner::admit(result)?.bytes())),
        Kind::Rune => format_rune(result[0]),
        Kind::Utf8Error => Some(format_utf8_error(result[0])),
        Kind::Rows(container, key, value) => format_rows(
            container,
            key,
            value,
            &rows_owner(container, key, value, result)?,
        ),
        Kind::Scalar(kind) => format_result(kind, result[0]),
        Kind::OptionalInt => match result {
            [0, 0] => Some("None".into()),
            [1, value] => Some(format!("Some({})", value as i64)),
            _ => None,
        },
        kind => format_span(kind, Owner::admit(result)?.words()),
    }
}

/// An independent owner of UTF-8 or bytes returned by a successful kernel.
struct TextOwner([u64; 2]);

impl Drop for TextOwner {
    fn drop(&mut self) {
        unsafe { utf8_v1::nc_utf8_release_v1(self.0.as_ptr(), ptr::null_mut(), ptr::null_mut()) };
    }
}

impl TextOwner {
    fn admit([address, bytes]: [u64; 2]) -> Option<Self> {
        let valid = (address == 0) == (bytes == 0)
            && bytes <= isize::MAX as u64
            && address.checked_add(bytes).is_some();
        valid.then(|| Self([address, bytes]))
    }

    fn bytes(&self) -> &[u8] {
        let [address, bytes] = self.0;
        if bytes == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(address as *const u8, bytes as usize) }
        }
    }

    fn format(&self) -> Option<String> {
        let text = str::from_utf8(self.bytes()).ok()?;
        Some(format!("{text:?}"))
    }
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

fn format_rows(
    container: Container,
    key: RowField,
    value: Option<RowField>,
    block: &Block,
) -> Option<String> {
    let format = |row, at, field| match (field, block.cell(row, at)?) {
        (RowField::Int, Cell::Word(word)) => Some(word.to_string()),
        (RowField::Rune, Cell::Word(word)) => format_rune(word as u64),
        (RowField::String, Cell::Text(text)) => Some(format!("{text:?}")),
        _ => None,
    };
    let mut out = String::from(match container {
        Container::Sequence => "[",
        Container::Map => "Map [",
        Container::Set => "Set [",
    });
    for row in 0..block.handle()[1] as usize {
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

/// One leaf of a structured result: a scalar word, or an owner unless its
/// words were invalid.
enum Leaf {
    Word(u64),
    Span(Option<Owner>),
    Text(Option<TextOwner>),
    Rows(Option<Block>),
    /// A value named by a word, unless the word was invalid.
    Shown(Option<String>),
}

impl Leaf {
    fn format(&self, kind: Kind) -> Option<String> {
        match (self, kind) {
            (Self::Word(word), Kind::Scalar(kind)) => format_result(kind, *word),
            (Self::Word(word), Kind::Rune) => format_rune(*word),
            (Self::Word(word), Kind::Utf8Error) => Some(format_utf8_error(*word)),
            (Self::Text(owner), Kind::STRING) => owner.as_ref()?.format(),
            (Self::Text(owner), Kind::Bytes) => Some(format!("{:?}", owner.as_ref()?.bytes())),
            (Self::Shown(text), _) => text.clone(),
            (Self::Rows(owner), Kind::Rows(container, key, value)) => {
                format_rows(container, key, value, owner.as_ref()?)
            }
            (Self::Span(owner), kind) => format_span(kind, owner.as_ref()?.words()),
            _ => None,
        }
    }

    /// Padding of an absent payload: a zero word or an empty owner.
    fn inert(&self) -> bool {
        match self {
            Self::Word(word) => *word == 0,
            Self::Shown(_) => false,
            Self::Span(owner) => owner.as_ref().is_some_and(|owner| owner.words().is_empty()),
            Self::Text(owner) => owner.as_ref().is_some_and(|owner| owner.0 == [0, 0]),
            Self::Rows(owner) => owner.as_ref().is_some_and(|owner| owner.handle() == [0, 0]),
        }
    }
}

/// Take ownership of every span before formatting any field, so dropping the
/// leaves releases each one once even if a later field is malformed.
fn structured(
    output: &Output<'_>,
    result: &[u64],
    show: &dyn Fn(Kind, u64) -> Option<String>,
) -> Option<String> {
    let mut kinds = Vec::new();
    for value in output.values() {
        value.lanes(&mut |kind| kinds.push(kind));
    }
    let mut words = result.iter().copied();
    let mut addresses = HashSet::new();
    let mut leaves = Vec::with_capacity(kinds.len());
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
        // Two fields never share one owner.
        let distinct = count == 0 || addresses.insert(word);
        let handle = distinct.then_some([word, count]);
        leaves.push(match kind {
            Kind::Rows(container, key, value) => {
                Leaf::Rows(handle.and_then(|words| rows_owner(container, key, value, words)))
            }
            // Bytes have the storage of text.
            Kind::STRING | Kind::Bytes => Leaf::Text(handle.and_then(TextOwner::admit)),
            _ => Leaf::Span(handle.and_then(Owner::admit)),
        });
    }
    let mut leaves = leaves.as_slice();
    let mut out = String::new();
    if let Output::Record(fields) = output {
        for (i, (name, value)) in fields.iter().enumerate() {
            let separator = if i == 0 { "" } else { ", " };
            write!(out, "{separator}{name}: ").unwrap();
            render(value, &mut leaves, &mut out)?;
        }
    } else {
        out.push_str("result: ");
        render(output.values().next()?, &mut leaves, &mut out)?;
    }
    Some(out)
}

/// Consume the lanes of an alternative that the tag did not select.
fn absent(layout: &Layout<'_>, leaves: &mut &[Leaf]) -> Option<()> {
    let mut count = 0;
    layout.lanes(&mut |_| count += 1);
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
fn render(layout: &Layout<'_>, leaves: &mut &[Leaf], out: &mut String) -> Option<()> {
    let tag = |leaves: &mut &[Leaf]| match next(leaves)? {
        Leaf::Word(tag) => usize::try_from(*tag).ok(),
        _ => None,
    };
    match layout {
        Layout::Unit => out.push_str("()"),
        Layout::Leaf(kind) => out.push_str(&next(leaves)?.format(*kind)?),
        Layout::Range(..) => {
            out.push_str(&next(leaves)?.format(Kind::Scalar(wire::Kind::I64))?);
        }
        Layout::Vector(_) => out.push_str(&next(leaves)?.format(Kind::Sequence)?),
        Layout::Typed(_, layout) => render(layout, leaves, out)?,
        Layout::Tuple(items) => {
            out.push('(');
            render_list(items, leaves, out)?;
            out.push_str(if items.len() == 1 { ",)" } else { ")" });
        }
        Layout::Record(fields) => {
            out.push('⟨');
            for (i, (name, field)) in fields.iter().enumerate() {
                let separator = if i == 0 { "" } else { " ∥ " };
                write!(out, "{separator}{name}: ").unwrap();
                render(field, leaves, out)?;
            }
            out.push('⟩');
        }
        Layout::Option(item) => match tag(leaves)? {
            0 => {
                absent(item, leaves)?;
                out.push_str("None");
            }
            1 => {
                out.push_str("Some(");
                render(item, leaves, out)?;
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
                    render(case, leaves, out)?;
                    out.push(')');
                } else {
                    absent(case, leaves)?;
                }
            }
        }
        Layout::Variant(cases) => {
            let selected = tag(leaves)?;
            if selected >= cases.len() {
                return None;
            }
            for (i, case) in cases.iter().enumerate() {
                if i != selected {
                    for field in &case.fields {
                        absent(field, leaves)?;
                    }
                } else if case.opaque {
                    // Read the hidden fields, but publish only the type.
                    render_list(&case.fields, leaves, &mut String::new())?;
                    write!(out, "<opaque {}>", case.name).unwrap();
                } else {
                    write!(out, "{}(", case.name).unwrap();
                    render_list(&case.fields, leaves, out)?;
                    out.push(')');
                }
            }
        }
    }
    Some(())
}

fn render_list(layouts: &[Layout<'_>], leaves: &mut &[Leaf], out: &mut String) -> Option<()> {
    for (i, layout) in layouts.iter().enumerate() {
        if i != 0 {
            out.push_str(", ");
        }
        render(layout, leaves, out)?;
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
            write!(out, "({key}, {value})").unwrap();
        } else {
            write!(out, "{}", entry[0]).unwrap();
        }
    }
    out.push(']');
    Some(out)
}
