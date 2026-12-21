//! Standalone admission, publication and dynamic bounds diagnostics for flat
//! collections. Kernel execution stays in the verified emitted object.
use super::{
    Failure, Options, Rejection,
    flat_wire::{Kind, Metadata},
    format_result, owned_text, parse, read_input, sequence_i64_v1, snapshot_unavailable,
    table_i64_v1, tessera_launcher_entry_v1, wire,
};
use serde_json::Value;
use std::{fmt::Write as _, ptr, slice};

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

    let mut result = [0; 2];
    let mut failure = [0; 3];
    // Verified word signature and disjoint result/failure buffers. The
    // parsed strings and canonical word spans stay live through the call.
    let status = unsafe {
        tessera_launcher_entry_v1(args.as_ptr(), result.as_mut_ptr(), failure.as_mut_ptr())
    };
    drop((values, spans));
    match status {
        0 => {
            let value = match metadata.result {
                Kind::Scalar(wire::Kind::String) => unsafe { owned_text(result) },
                Kind::Scalar(kind) => format_result(kind, result[0]),
                Kind::OptionalInt => match result {
                    [0, 0] => Some("None".into()),
                    [1, value] => Some(format!("Some({})", value as i64)),
                    _ => None,
                },
                kind => unsafe { format_span(kind, result) },
            }
            .ok_or_else(|| {
                Failure::internal("native kernel returned an invalid flat collection result")
            })?;
            Ok(format!("⟨result: {value}⟩\n"))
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
    failure: [u64; 3],
) -> Result<Rejection<'static>, Failure<'static>> {
    let site = metadata
        .site(failure[0] as usize)
        .ok_or_else(|| Failure::internal("native kernel returned an unknown failure site"))?;
    if !site.index && failure[1..] == [0, 0] {
        return Ok(Rejection::Static {
            message: site.message,
            json: site.json,
        });
    }
    if !site.index || failure[1] != 1 {
        return Err(Failure::internal(
            "native kernel returned an invalid failure lane",
        ));
    }
    let index = failure[2] as i64;
    let prefix = if index < 0 { "offset" } else { "index" };
    let message = format!("{}{prefix} {index} is out of bounds", site.message);
    let mut record: serde_json::Map<String, Value> = serde_json::from_str(site.json)
        .map_err(|_| Failure::internal("invalid native bounds metadata"))?;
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

/// The verified result is an independent i64 span. Decode before releasing it
/// and publish only after all formatting and validation have succeeded.
unsafe fn format_span(kind: Kind, result: [u64; 2]) -> Option<String> {
    let [address, count] = result;
    let bytes = count.checked_mul(8)?;
    if bytes > isize::MAX as u64
        || address.checked_add(bytes).is_none()
        || (count == 0 && address != 0)
        || (count != 0 && (address == 0 || address % 8 != 0))
    {
        return None;
    }
    let owner = Owner(result);
    let words = if count == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(owner.0[0] as *const i64, count as usize) }
    };
    let mut out = match kind {
        Kind::Map => String::from("Map ["),
        Kind::Set => String::from("Set ["),
        _ => String::from("["),
    };
    if kind.pairs() && count % 2 != 0 {
        return None;
    }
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
