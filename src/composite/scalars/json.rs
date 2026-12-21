//! Type checking for the JSON loops in `stdlib/1/json.tes`.
use super::Kind;

mod buffer;
mod decode;
#[allow(dead_code, unused_macros)]
pub(super) mod native_input;
pub(super) mod quote;
include!("json/lexical.rs");
include!("json/runtime.rs");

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
