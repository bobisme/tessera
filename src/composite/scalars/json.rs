//! Token and collection primitives for the JSON loops in `stdlib/1/json.tes`.

use super::runtime::{Kind, Nominal, Scalar};
use super::table_storage::Key;
use std::sync::Arc;

mod buffer;
mod decode;
mod quote;
pub(super) use buffer::Buffer;

#[derive(Clone, Copy, Debug)]
pub(crate) enum JsonOp {
    Look,
    Token,
    Quote,
    ByteLength,
    Push,
    Remember,
    Finish,
    Entry,
}

const LIMIT_FIELDS: [&str; 4] = ["bytes", "depth", "nodes", "tokenBytes"];

impl JsonOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "jsonLook" => Self::Look,
            "jsonToken" => Self::Token,
            "jsonQuote" => Self::Quote,
            "jsonByteLength" => Self::ByteLength,
            "jsonPush" => Self::Push,
            "jsonRemember" => Self::Remember,
            "jsonFinish" => Self::Finish,
            "jsonEntry" => Self::Entry,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Look => "jsonLook",
            Self::Token => "jsonToken",
            Self::Quote => "jsonQuote",
            Self::ByteLength => "jsonByteLength",
            Self::Push => "jsonPush",
            Self::Remember => "jsonRemember",
            Self::Finish => "jsonFinish",
            Self::Entry => "jsonEntry",
        }
    }

    pub(super) fn arity(self) -> usize {
        match self {
            Self::Look | Self::Token => 3,
            Self::ByteLength => 1,
            _ => 2,
        }
    }

    pub(super) fn kind<'a>(
        self,
        input: &Kind,
        mut args: impl Iterator<Item = &'a Kind>,
    ) -> Result<Kind, String> {
        let (arg, extra) = (args.next(), args.next());
        use Kind::*;
        fn buffer(kind: &Kind) -> bool {
            matches!(kind, Nominal(id) if id.name == "Buffer")
        }
        let kind = match (self, input, arg, extra) {
            (Self::Look | Self::Token, Nominal(id), Some(offset), Some(limits))
                if id.name == "ReadInput" && offset.integer() && limit_kind(limits) =>
            {
                let success = if matches!(self, Self::Look) {
                    [("at", Kind::INT), ("rune", Kind::INT)]
                } else {
                    [("at", Kind::INT), ("text", String)]
                };
                Kind::result(
                    kind_record(success),
                    kind_record([("at", Kind::INT), ("code", String)]),
                )
            }
            (Self::Quote, String, Some(cap), None) if cap.integer() => {
                Option(Tuple([String, Kind::INT].into()).into())
            }
            (Self::ByteLength, String, None, None) => Kind::INT,
            (Self::Push, Seq(item), Some(value), None) if item.accepts(value) => input.clone(),
            (Self::Push, input, Some(_), None) if buffer(input) => input.clone(),
            (Self::Remember, input, Some(String), None) if buffer(input) => {
                Option(input.clone().into())
            }
            (Self::Finish, input, Some(sample), None) if buffer(input) => {
                if sample == &String {
                    String
                } else {
                    Kind::seq(sample.clone())
                }
            }
            (Self::Entry, Map(key, value), Some(index), None)
                if **key == String && index.integer() =>
            {
                Tuple([String, (**value).clone()].into())
            }
            _ => return Err(format!("invalid {} operands", self.name())),
        };
        Ok(kind)
    }

    pub(super) fn apply(self, input: &Scalar, mut args: impl Iterator<Item = Scalar>) -> Scalar {
        let (arg, extra) = (args.next(), args.next());
        use Scalar::*;
        match (self, input, arg, extra) {
            (Self::Look | Self::Token, Variant(_, _, args), Some(Int(offset)), Some(limits)) => {
                let input = match args.as_ref() {
                    [Bytes(bytes)] => bytes,
                    [String(text)] => text.as_bytes(),
                    _ => unreachable!("checked JSON lexical input"),
                };
                let limits = Limits::read(&limits).expect("validated JSON limits");
                let offset = usize::try_from(offset).expect("nonnegative JSON cursor");
                let outcome = if matches!(self, Self::Look) {
                    decode::look(input, offset, limits).map(|(offset, rune)| {
                        record([("at", Int(offset as i64)), ("rune", Int(rune))])
                    })
                } else {
                    decode::token(input, offset, limits).map(|(offset, text)| {
                        record([("at", Int(offset as i64)), ("text", String(text))])
                    })
                };
                Result(outcome.map(Arc::new).map_err(|error| {
                    record([
                        ("at", Int(error.offset as i64)),
                        ("code", String(error.code.into())),
                    ])
                    .into()
                }))
            }
            (Self::Quote, String(text), Some(Int(cap)), None) => Option(
                quote::string(text, usize::try_from(cap).expect("nonnegative quote cap")).map(
                    |text| {
                        let len = text.len() as i64;
                        Tuple([String(text.into()), Int(len)].into()).into()
                    },
                ),
            ),
            (Self::ByteLength, String(text), None, None) => Int(text.len() as i64),
            (Self::Push, Seq(items), Some(item), None) => {
                Seq(items.iter().cloned().chain([item]).collect())
            }
            (Self::Push, Variant(..), Some(item), None) => {
                update_buffer(input, item, None).expect("unkeyed append succeeds")
            }
            (Self::Remember, Variant(..), Some(String(key)), None) => {
                Option(update_buffer(input, Unit, Some(key)).map(Arc::new))
            }
            (Self::Finish, Variant(..), Some(sample), None) => with_buffer(input, |_, buffer| {
                buffer.read(|items| {
                    if matches!(sample, String(_)) {
                        String(
                            items
                                .iter()
                                .map(|item| {
                                    let String(text) = item else {
                                        unreachable!("JSON output chunk")
                                    };
                                    text.as_ref()
                                })
                                .collect::<std::string::String>()
                                .into(),
                        )
                    } else {
                        Seq(items.into())
                    }
                })
            }),
            (Self::Entry, Map(entries), Some(Int(index)), None) => {
                let Some((Key::String(key), value)) = entries.entry_at(index as usize) else {
                    unreachable!("index and key checked by JSON writer")
                };
                Tuple([String(key.clone()), value.clone()].into())
            }
            _ => unreachable!("checked JSON operands"),
        }
    }
}

fn limit_kind(kind: &Kind) -> bool {
    matches!(kind, Kind::Record(fields) if fields.len() == LIMIT_FIELDS.len()
        && fields.iter().zip(LIMIT_FIELDS).all(|((field, kind), name)| field == name && kind.integer()))
}

fn kind_record<const N: usize>(fields: [(&str, Kind); N]) -> Kind {
    Kind::Record(
        fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    )
}

fn record<const N: usize>(fields: [(&str, Scalar); N]) -> Scalar {
    Scalar::Record(
        fields
            .into_iter()
            .map(|(name, value)| (name.into(), value))
            .collect(),
    )
}

fn with_buffer<T>(input: &Scalar, action: impl FnOnce(&Nominal, &Buffer) -> T) -> T {
    let Scalar::Variant(id, _, payload) = input else {
        unreachable!("checked buffer")
    };
    match payload.as_ref() {
        [] => action(id, &Buffer::default()),
        [Scalar::AppendBuffer(buffer)] => action(id, buffer),
        _ => unreachable!("internal buffer payload"),
    }
}

fn update_buffer(input: &Scalar, item: Scalar, key: Option<Arc<str>>) -> Option<Scalar> {
    with_buffer(input, |id, buffer| {
        buffer
            .push(item, key)
            .map(|next| variant(id, "BufferStorage", [Scalar::AppendBuffer(next)]))
    })
}

fn variant(id: &Nominal, name: &'static str, payload: impl Into<Arc<[Scalar]>>) -> Scalar {
    Scalar::Variant(id.clone(), name.into(), payload.into())
}

#[derive(Clone, Copy)]
struct Limits {
    bytes: usize,
    token_bytes: usize,
}

impl Limits {
    fn read(input: &Scalar) -> Parsed<Self> {
        let Scalar::Record(fields) = input else {
            unreachable!("checked JSON limits")
        };
        let read = |i: usize| {
            let Scalar::Int(value) = fields[i].1 else {
                unreachable!("checked JSON limit field")
            };
            usize::try_from(value).map_err(|_| Error::new(0, "invalidLimits"))
        };
        Ok(Self {
            bytes: read(0)?,
            token_bytes: read(3)?,
        })
    }
}

#[derive(Debug)]
struct Error {
    offset: usize,
    code: &'static str,
}

impl Error {
    fn new(offset: usize, code: &'static str) -> Self {
        Self { offset, code }
    }
}

type Parsed<T> = Result<T, Error>;
