// Chunk storage and UTF-8 kernels for `std.bytes`, shared by the interpreter
// and standalone CPU builds.

use super::runtime::{Chunks, Scalar};
use crate::integer::Integer;
#[allow(unused_imports)]
use crate::integer::prelude::*;

pub(super) fn push(fragments: &Scalar, chunk: &Scalar) -> Scalar {
    let Scalar::Variant(id, _, payload) = fragments else {
        unreachable!("checked byte fragments")
    };
    let next = match payload.as_ref() {
        [] => [chunk.clone()].into(),
        // Chunks hold bytes only, so none can hold this storage.
        [Scalar::Fragments(chunks)] => chunks.0.append(0, 1, std::iter::once(chunk.clone())),
        _ => unreachable!("internal byte fragments"),
    };
    Scalar::Variant(
        id.clone(),
        "StoredFragments".into(),
        [Scalar::Fragments(Chunks(next))].into(),
    )
}

pub(super) fn join(fragments: &Scalar, used: &Scalar) -> Scalar {
    let (Scalar::Variant(_, _, payload), Scalar::Int(used)) = (fragments, used) else {
        unreachable!("checked byte fragments")
    };
    // The count of bytes in memory. Of a larger number nothing is reserved.
    let used = used.word_or_error().map_or(0, |used| used as usize);
    match payload.as_ref() {
        [] => join_items(&[], used),
        [Scalar::Fragments(chunks)] => join_items(&chunks.0, used),
        _ => unreachable!("internal byte fragments"),
    }
}

pub(super) fn decode(chunk: &Scalar, carry: &Scalar) -> Scalar {
    let (Scalar::Bytes(chunk), Scalar::Bytes(carry)) = (chunk, carry) else {
        unreachable!("checked byte chunks")
    };
    Scalar::Result(
        decode_chunk(carry, chunk)
            .map(|(text, pending)| {
                Scalar::Tuple([Scalar::String(text.into()), Scalar::Bytes(pending.into())].into())
                    .into()
            })
            .map_err(|offset| Scalar::int(offset as i64).into()),
    )
}

fn join_items(items: &[Scalar], used: usize) -> Scalar {
    if let [chunk] = items {
        return chunk.clone();
    }
    let mut joined = Vec::with_capacity(used);
    for item in items {
        let Scalar::Bytes(chunk) = item else {
            unreachable!("checked byte chunk")
        };
        joined.extend_from_slice(chunk);
    }
    debug_assert_eq!(joined.len(), used);
    Scalar::Bytes(joined.into())
}

/// Return complete scalars and an owned tail of at most three bytes.
/// Combine a split scalar on the stack before validating the rest in place.
fn decode_chunk(carry: &[u8], chunk: &[u8]) -> Result<(Arc<str>, Arc<[u8]>), usize> {
    if carry.len() > 3 {
        return Err(0);
    }
    let mut head_bytes = [0; 4];
    head_bytes[..carry.len()].copy_from_slice(carry);
    let mut consumed = 0;
    let head = if carry.is_empty() {
        ""
    } else {
        loop {
            let end = carry.len() + consumed;
            match std::str::from_utf8(&head_bytes[..end]) {
                Ok(text) => break text,
                Err(error) if error.error_len().is_some() => return Err(0),
                Err(_) => match chunk.get(consumed) {
                    Some(byte) => head_bytes[end] = *byte,
                    None => return Ok(("".into(), head_bytes[..end].into())),
                },
            }
            consumed += 1;
        }
    };
    let rest = &chunk[consumed..];
    let (valid, pending) = match std::str::from_utf8(rest) {
        Ok(text) => (text, &[][..]),
        Err(error) if error.error_len().is_some() => {
            return Err(carry.len() + consumed + error.valid_up_to());
        }
        Err(error) => {
            let (valid, pending) = rest.split_at(error.valid_up_to());
            (
                std::str::from_utf8(valid).expect("validated prefix"),
                pending,
            )
        }
    };
    let text = if head.is_empty() {
        valid.into()
    } else {
        format!("{head}{valid}").into()
    };
    Ok((text, pending.into()))
}

/// The offset of a needle in a view, from the start of the view.
pub(super) fn found(
    view: &Scalar,
    needle: &Scalar,
    search: fn(&[u8], &[u8]) -> Option<usize>,
) -> Scalar {
    let (Scalar::Record(fields), Scalar::Bytes(needle)) = (view, needle) else {
        unreachable!("checked byte search")
    };
    let [
        (_, Scalar::Bytes(source)),
        (_, Scalar::Int(start)),
        (_, Scalar::Int(end)),
    ] = fields.as_ref()
    else {
        unreachable!("checked byte view fields")
    };
    // No part of the bytes starts or ends at a larger number.
    let place = |at: &Integer| usize::try_from(at.word_or_error().ok()?).ok();
    let found = place(start)
        .zip(place(end))
        .and_then(|(start, end)| source.get(start..end))
        .and_then(|view| search(view, needle));
    Scalar::Option(found.map(|offset| Scalar::int(offset as i64).into()))
}

/// `Bytes` with the values of a `Seq U8`.
pub(super) fn pack(values: &Scalar) -> Scalar {
    let Scalar::Seq(values) = values else {
        unreachable!("checked byte sequence")
    };
    let byte = |value: &Scalar| match value {
        Scalar::Int(byte) if let Ok(byte) = byte.word_or_error() => byte as u8,
        _ => unreachable!("checked byte"),
    };
    Scalar::Bytes(values.iter().map(byte).collect())
}

/// The values in `Bytes`, as a `Seq U8`.
pub(super) fn unpack(bytes: &Scalar) -> Scalar {
    let Scalar::Bytes(bytes) = bytes else {
        unreachable!("checked bytes")
    };
    Scalar::Seq(bytes.iter().map(|&byte| Scalar::int(byte.into())).collect())
}
