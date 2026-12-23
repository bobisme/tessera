//! Type checking for the JSON loops in `stdlib/1/json.tes`.
use super::Kind;

pub(super) mod decode;
#[allow(dead_code, unused_macros)]
pub(super) mod native_input;
pub(super) mod quote;
include!("json/lexical.rs");
include!("json/runtime.rs");

impl JsonOp {
    pub(crate) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "jsonLook" => Self::Look,
            "jsonToken" => Self::Token,
            "jsonQuote" => Self::Quote,
            _ => return None,
        })
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Look => "jsonLook",
            Self::Token => "jsonToken",
            Self::Quote => "jsonQuote",
        }
    }

    pub(super) fn arity(self) -> usize {
        match self {
            Self::Look | Self::Token => 3,
            Self::Quote => 2,
        }
    }

    pub(super) fn kind<'a>(
        self,
        input: &Kind,
        mut args: impl Iterator<Item = &'a Kind>,
    ) -> Result<Kind, String> {
        let (arg, extra) = (args.next(), args.next());
        use Kind::*;
        let settings = |kind: &Kind| {
            matches!(kind, Tuple(items) if matches!(items.as_ref(), [bytes, token, Bool]
                if bytes.integer() && token.integer()))
        };
        Ok(match (self, input, arg, extra) {
            (Self::Look, Bytes, Some(at), Some(extra)) if at.integer() && settings(extra) => {
                Tuple([Kind::INT, Kind::INT].into())
            }
            (Self::Token, Bytes, Some(at), Some(extra)) if at.integer() && settings(extra) => {
                Tuple([Kind::INT, Kind::INT, String].into())
            }
            (Self::Quote, String, Some(cap), None) if cap.integer() => {
                Tuple([String, Kind::INT].into())
            }
            _ => return Err(format!("invalid {} operands", self.name())),
        })
    }
}
