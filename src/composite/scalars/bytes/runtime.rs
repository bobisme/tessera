// Chunk storage and UTF-8 kernels for `std.bytes`, shared by the interpreter
// and standalone CPU builds.

use super::json::Buffer;
use super::runtime::Scalar;

pub(super) fn push(fragments: &Scalar, chunk: &Scalar) -> Scalar {
    let Scalar::Variant(id, _, payload) = fragments else {
        unreachable!("checked byte fragments")
    };
    with_fragments(payload, |buffer| {
        let next = buffer.push(chunk.clone(), None).expect("unkeyed append");
        Scalar::Variant(
            id.clone(),
            "StoredFragments".into(),
            [Scalar::AppendBuffer(next)].into(),
        )
    })
}

pub(super) fn join(fragments: &Scalar, used: &Scalar) -> Scalar {
    let (Scalar::Variant(_, _, payload), Scalar::Int(used)) = (fragments, used) else {
        unreachable!("checked byte fragments")
    };
    with_fragments(payload, |buffer| {
        buffer.read(|items| join_items(items, *used as usize))
    })
}

pub(super) fn decode(chunk: &Scalar, carry: &Scalar) -> Scalar {
    let (Scalar::Bytes(chunk), Scalar::Bytes(carry)) = (chunk, carry) else {
        unreachable!("checked byte chunks")
    };
    Scalar::Result(
        decode_chunk(carry, chunk)
            .map(|(text, pending)| {
                Scalar::Tuple([Scalar::String(text), Scalar::Bytes(pending)].into()).into()
            })
            .map_err(|offset| Scalar::Int(offset as i64).into()),
    )
}

fn with_fragments<T>(payload: &[Scalar], action: impl FnOnce(&Buffer) -> T) -> T {
    match payload {
        [] => action(&Buffer::default()),
        [Scalar::AppendBuffer(buffer)] => action(buffer),
        _ => unreachable!("internal byte fragments"),
    }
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

/// `Bytes` with the values of a `Seq Byte`.
pub(super) fn pack(values: &Scalar) -> Scalar {
    let Scalar::Seq(values) = values else {
        unreachable!("checked byte sequence")
    };
    let byte = |value: &Scalar| match value {
        Scalar::Int(byte) => *byte as u8,
        _ => unreachable!("checked byte"),
    };
    Scalar::Bytes(values.iter().map(byte).collect())
}

/// The values in `Bytes`, as a `Seq Byte`.
pub(super) fn unpack(bytes: &Scalar) -> Scalar {
    let Scalar::Bytes(bytes) = bytes else {
        unreachable!("checked bytes")
    };
    Scalar::Seq(bytes.iter().map(|&byte| Scalar::Int(byte.into())).collect())
}
