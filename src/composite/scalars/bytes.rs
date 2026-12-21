//! Private search, chunk storage and UTF-8 kernels for `std.bytes`.
use super::json::Buffer;
use super::runtime::{Kind, Scalar};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub(crate) enum ByteOp {
    Find,
    PushChunk,
    JoinChunks,
    DecodeChunk,
}

impl ByteOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "byteFind" => Self::Find,
            "bytePushChunk" => Self::PushChunk,
            "byteJoinChunks" => Self::JoinChunks,
            "byteDecodeChunk" => Self::DecodeChunk,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Find => "byteFind",
            Self::PushChunk => "bytePushChunk",
            Self::JoinChunks => "byteJoinChunks",
            Self::DecodeChunk => "byteDecodeChunk",
        }
    }

    pub(super) fn arity(self) -> usize {
        2
    }

    pub(super) fn kind<'a>(
        self,
        input: &Kind,
        mut args: impl Iterator<Item = &'a Kind>,
    ) -> Result<Kind, String> {
        use Kind::*;
        let fragments = matches!(input, Nominal(id) if id.name == "Fragments");
        Ok(match (self, input, args.next()) {
            (Self::Find, Record(fields), Some(Bytes)) if view_fields(fields) => {
                Option(Kind::INT.into())
            }
            (Self::PushChunk, _, Some(Bytes)) if fragments => input.clone(),
            (Self::JoinChunks, _, Some(used)) if fragments && used.integer() => Bytes,
            (Self::DecodeChunk, Bytes, Some(Bytes)) => {
                Kind::result(Tuple([String, Bytes].into()), Kind::INT)
            }
            _ => return Err(format!("invalid {} operands", self.name())),
        })
    }

    pub(super) fn apply(self, input: &Scalar, mut args: impl Iterator<Item = Scalar>) -> Scalar {
        use Scalar::*;
        match (self, input, args.next()) {
            (Self::Find, Record(fields), Some(Bytes(needle))) => {
                let [(_, Bytes(source)), (_, Int(start)), (_, Int(end))] = fields.as_ref() else {
                    unreachable!("checked byte view fields")
                };
                let found = usize::try_from(*start)
                    .ok()
                    .zip(usize::try_from(*end).ok())
                    .and_then(|(start, end)| source.get(start..end))
                    .and_then(|view| memchr::memmem::find(view, &needle));
                Option(found.map(|offset| Arc::new(Int(offset as i64))))
            }
            (Self::PushChunk, Variant(id, _, payload), Some(chunk @ Bytes(_))) => {
                with_fragments(payload, |buffer| {
                    let next = buffer.push(chunk, None).expect("unkeyed append");
                    Variant(
                        id.clone(),
                        "StoredFragments".into(),
                        [AppendBuffer(next)].into(),
                    )
                })
            }
            (Self::JoinChunks, Variant(_, _, payload), Some(Int(used))) => {
                with_fragments(payload, |buffer| {
                    buffer.read(|items| join(items, used as usize))
                })
            }
            (Self::DecodeChunk, Bytes(chunk), Some(Bytes(carry))) => Result(
                decode_chunk(&carry, chunk)
                    .map(|(text, pending)| Tuple([String(text), Bytes(pending)].into()).into())
                    .map_err(|offset| Int(offset as i64).into()),
            ),
            _ => unreachable!("checked byte operands"),
        }
    }
}

fn view_fields(fields: &[(std::string::String, Kind)]) -> bool {
    fields.iter().map(|(name, kind)| (name.as_str(), kind)).eq([
        ("source", &Kind::Bytes),
        ("at", &Kind::INT),
        ("end", &Kind::INT),
    ])
}

fn with_fragments<T>(payload: &[Scalar], action: impl FnOnce(&Buffer) -> T) -> T {
    match payload {
        [] => action(&Buffer::default()),
        [Scalar::AppendBuffer(buffer)] => action(buffer),
        _ => unreachable!("internal byte fragments"),
    }
}

fn join(items: &[Scalar], used: usize) -> Scalar {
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
