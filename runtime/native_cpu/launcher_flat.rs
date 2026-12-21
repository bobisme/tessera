//! Standalone admission, publication and dynamic bounds diagnostics for flat
//! collections. Kernel execution stays in the verified emitted object.
use super::{
    Failure, Options, Rejection,
    flat_wire::{Detail, Kind, Metadata, Output, Value as Field},
    format_result, owned_text, parse, read_input, sequence_i64_v1, snapshot_unavailable,
    table_i64_v1, tessera_launcher_entry_v1, wire,
};
use serde_json::Value;
use std::{collections::HashSet, fmt::Write as _, ptr, slice};

pub(super) fn run(
    metadata: Metadata<'static>,
    options: Options<'_>,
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
    let raw = read_input(options.input.unwrap_or("-"))?;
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
        let expected = metadata.params().len();
        if actual == expected {
            Ok(())
        } else {
            Err(precondition(format!(
                "expected {expected} scalar arguments, got {actual}"
            )))
        }
    };
    if metadata.params().any(Kind::requires_json) {
        values = serde_json::from_str::<Vec<Value>>(&raw)
            .map_err(|error| precondition(format!("expected a JSON argument array: {error}")))?;
        arity(values.len())?;
        for (i, (kind, value)) in metadata.params().zip(&values).enumerate() {
            admit(kind, value, &mut args, &mut spans)
                .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?;
        }
    } else {
        let words = raw.split_whitespace();
        arity(words.clone().count())?;
        for (i, (kind, word)) in metadata.params().zip(words).enumerate() {
            let Kind::Scalar(kind) = kind else {
                unreachable!("flat parameters require JSON")
            };
            args.push(
                parse(kind, word)
                    .map_err(|why| precondition(format!("argument {}: {why}", i + 1)))?,
            );
        }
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
            let output = match &metadata.result {
                Output::Single(kind) => single(*kind, [result[0], result.get(1).map_or(0, |&w| w)])
                    .map(|value| format!("result: {value}")),
                output => structured(output, &result),
            }
            .ok_or_else(|| {
                Failure::internal("native kernel returned an invalid flat collection result")
            })?;
            Ok(format!("⟨{output}⟩\n"))
        }
        1 => Err(diagnostic(&metadata, failure)?),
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

fn admit(
    kind: Kind,
    value: &Value,
    args: &mut Vec<u64>,
    spans: &mut Vec<Vec<i64>>,
) -> Result<(), String> {
    let expected = || format!("expected {}", kind.stock_name());
    match kind {
        Kind::Scalar(wire::Kind::String) => {
            let text = value.as_str().ok_or_else(expected)?;
            args.extend([text.as_ptr() as u64, text.len() as u64]);
        }
        Kind::Scalar(kind) => {
            if !value.is_number() && !value.is_boolean() {
                return Err(expected());
            }
            args.push(parse(kind, &value.to_string()).map_err(|_| expected())?);
        }
        _ => {
            let input = value.as_array().ok_or_else(|| match kind {
                Kind::Map => "expected a JSON array of map entries".into(),
                Kind::Set => "expected Seq Int".into(),
                _ => expected(),
            })?;
            let mut words = Vec::new();
            for (i, item) in input.iter().enumerate() {
                let at = i + 1;
                match kind {
                    Kind::Map => {
                        let item = pair(item, || {
                            format!("map entry {at} must be a [key, value] pair")
                        })?;
                        words.push(
                            integer(&item[0])
                                .map_err(|why| format!("map entry {at} key: {why}"))?,
                        );
                        words.push(
                            integer(&item[1])
                                .map_err(|why| format!("map entry {at} value: {why}"))?,
                        );
                    }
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
            match kind {
                Kind::Map => table_i64_v1::canonicalize(&mut words, 2),
                Kind::Set => table_i64_v1::canonicalize(&mut words, 1),
                _ => {}
            }
            args.extend([words.as_ptr() as u64, words.len() as u64]);
            spans.push(words);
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
        Kind::Scalar(wire::Kind::String) => unsafe { owned_text(result) },
        Kind::Scalar(kind) => format_result(kind, result[0]),
        Kind::OptionalInt => match result {
            [0, 0] => Some("None".into()),
            [1, value] => Some(format!("Some({})", value as i64)),
            _ => None,
        },
        kind => format_span(kind, Owner::admit(result)?.words()),
    }
}

/// One leaf of a structured result: a scalar word, or a span owner unless
/// its words were invalid.
enum Leaf {
    Word(u64),
    Span(Option<Owner>),
}

impl Leaf {
    fn format(&self, kind: Kind) -> Option<String> {
        match (self, kind) {
            (Self::Word(word), Kind::Scalar(kind)) => format_result(kind, *word),
            (Self::Span(owner), kind) => format_span(kind, owner.as_ref()?.words()),
            _ => None,
        }
    }

    /// Padding of an absent payload: a zero word or an empty owner.
    fn inert(&self) -> bool {
        match self {
            Self::Word(word) => *word == 0,
            Self::Span(owner) => owner.as_ref().is_some_and(|owner| owner.words().is_empty()),
        }
    }
}

/// Take ownership of every span before formatting any field, so dropping the
/// leaves releases each one once even if a later field is malformed.
fn structured(output: &Output<'_>, result: &[u64]) -> Option<String> {
    let mut words = result.iter().copied();
    let mut addresses = HashSet::new();
    let mut fields = Vec::new();
    for field in output.values() {
        let tag = matches!(field, Field::Option(_)).then(|| words.next());
        let mut leaves = Vec::new();
        for kind in field.leaves() {
            let word = words.next()?;
            leaves.push(if kind.is_span() {
                let count = words.next()?;
                // Two fields never share one owner.
                let distinct = count == 0 || addresses.insert(word);
                Leaf::Span(distinct.then(|| Owner::admit([word, count])).flatten())
            } else {
                Leaf::Word(word)
            });
        }
        fields.push((tag.flatten(), leaves));
    }
    let mut texts = Vec::new();
    for (field, (tag, leaves)) in output.values().zip(&fields) {
        texts.push(match (field, tag) {
            (Field::Leaf(kind), None) => leaves[0].format(*kind)?,
            (Field::Option(_), Some(0)) if leaves[0].inert() => "None".into(),
            (Field::Option(kind), Some(1)) => format!("Some({})", leaves[0].format(*kind)?),
            (Field::Tuple(kinds), None) => {
                let items = leaves
                    .iter()
                    .zip(kinds)
                    .map(|(leaf, &kind)| leaf.format(kind))
                    .collect::<Option<Vec<_>>>()?;
                let trailing = if items.len() == 1 { "," } else { "" };
                format!("({}{trailing})", items.join(", "))
            }
            _ => return None,
        });
    }
    Some(match output {
        Output::Record(names) => names
            .iter()
            .zip(texts)
            .map(|((name, _), value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join(", "),
        _ => format!("result: {}", texts.pop()?),
    })
}

fn format_span(kind: Kind, words: &[i64]) -> Option<String> {
    if kind.pairs() && words.len() % 2 != 0 {
        return None;
    }
    let mut out = match kind {
        Kind::Map => String::from("Map ["),
        Kind::Set => String::from("Set ["),
        _ => String::from("["),
    };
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
