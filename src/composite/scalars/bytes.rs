//! Private search, chunk storage and UTF-8 kernels for `std.bytes`.
use super::runtime::Kind;
use std::sync::Arc;

include!("bytes/runtime.rs");

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ByteOp {
    Find,
    PushChunk,
    JoinChunks,
    DecodeChunk,
    Pack,
    Unpack,
}

impl ByteOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "byteFind" => Self::Find,
            "bytePushChunk" => Self::PushChunk,
            "byteJoinChunks" => Self::JoinChunks,
            "byteDecodeChunk" => Self::DecodeChunk,
            "bytePack" => Self::Pack,
            "byteUnpack" => Self::Unpack,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Find => "byteFind",
            Self::PushChunk => "bytePushChunk",
            Self::JoinChunks => "byteJoinChunks",
            Self::DecodeChunk => "byteDecodeChunk",
            Self::Pack => "bytePack",
            Self::Unpack => "byteUnpack",
        }
    }

    pub(super) fn arity(self) -> usize {
        if matches!(self, Self::Pack | Self::Unpack) {
            1
        } else {
            2
        }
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
            (Self::Pack, Seq(item), None)
                if matches!(**item, Bottom | Int(Some((0..=255, 0..=255)))) =>
            {
                Bytes
            }
            (Self::Unpack, Bytes, None) => Kind::seq(Int(Some((0, 255)))),
            (Self::DecodeChunk, Bytes, Some(Bytes)) => {
                Kind::result(Tuple([String, Bytes].into()), Kind::INT)
            }
            _ => return Err(format!("invalid {} operands", self.name())),
        })
    }

    pub(super) fn apply(self, input: &Scalar, mut args: impl Iterator<Item = Scalar>) -> Scalar {
        match (self, input, args.next()) {
            (Self::Find, view, Some(needle)) => found(view, &needle, |text, needle| {
                memchr::memmem::find(text, needle)
            }),
            (Self::PushChunk, fragments, Some(chunk)) => push(fragments, &chunk),
            (Self::JoinChunks, fragments, Some(used)) => join(fragments, &used),
            (Self::DecodeChunk, chunk, Some(carry)) => decode(chunk, &carry),
            (Self::Pack, values, None) => pack(values),
            (Self::Unpack, bytes, None) => unpack(bytes),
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

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[path = "bytes/native_tests.rs"]
mod native_tests;
