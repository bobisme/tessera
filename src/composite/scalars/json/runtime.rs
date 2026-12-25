// Token primitives for the JSON loops in `stdlib/1/json.tes`.

use super::runtime::Scalar;
use crate::integer::Integer;
#[allow(unused_imports)]
use crate::integer::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JsonOp {
    Look,
    Token,
    Quote,
}

impl JsonOp {
    pub(super) fn apply(self, input: &Scalar, mut args: impl Iterator<Item = Scalar>) -> Scalar {
        let (arg, extra) = (args.next(), args.next());
        use Scalar::*;
        // A larger number is no limit, and lies after the end of any text.
        let count = |value: &Integer| match value.word_or_error() {
            Ok(value) => usize::try_from(value).expect("nonnegative JSON count"),
            Err(_) => usize::MAX,
        };
        match (self, input, arg, extra) {
            (Self::Look | Self::Token, Bytes(input), Some(Int(offset)), Some(Tuple(settings))) => {
                let [Int(bytes), Int(token_bytes), Bool(open)] = settings.as_ref() else {
                    unreachable!("checked JSON lexer settings")
                };
                let limits = Limits {
                    bytes: count(bytes),
                    token_bytes: count(token_bytes),
                };
                if matches!(self, Self::Look) {
                    let (at, rune) = decode::next(input, count(&offset), limits, *open);
                    Tuple([Scalar::int(at as i64), Scalar::int(rune)].into())
                } else {
                    let (at, code, text) = decode::read(input, count(&offset), limits, *open);
                    Tuple(
                        [
                            Scalar::int(at as i64),
                            Scalar::int(code),
                            String(text.into()),
                        ]
                        .into(),
                    )
                }
            }
            (Self::Quote, String(text), Some(Int(cap)), None) => {
                let quoted = quote::string(text, count(&cap));
                let size = quoted.as_ref().map_or(-1, |text| text.len() as i64);
                Tuple([String(quoted.unwrap_or_default().into()), Scalar::int(size)].into())
            }
            _ => unreachable!("checked JSON operands"),
        }
    }
}
