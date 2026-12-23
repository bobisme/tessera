// Token primitives for the JSON loops in `stdlib/1/json.tes`.

use super::runtime::Scalar;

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
        let count = |value: i64| usize::try_from(value).expect("nonnegative JSON count");
        match (self, input, arg, extra) {
            (Self::Look | Self::Token, Bytes(input), Some(Int(offset)), Some(Tuple(settings))) => {
                let [Int(bytes), Int(token_bytes), Bool(open)] = settings.as_ref() else {
                    unreachable!("checked JSON lexer settings")
                };
                let limits = Limits {
                    bytes: count(*bytes),
                    token_bytes: count(*token_bytes),
                };
                if matches!(self, Self::Look) {
                    let (at, rune) = decode::next(input, count(offset), limits, *open);
                    Tuple([Int(at as i64), Int(rune)].into())
                } else {
                    let (at, code, text) = decode::read(input, count(offset), limits, *open);
                    Tuple([Int(at as i64), Int(code), String(text.into())].into())
                }
            }
            (Self::Quote, String(text), Some(Int(cap)), None) => {
                let quoted = quote::string(text, count(cap));
                let size = quoted.as_ref().map_or(-1, |text| text.len() as i64);
                Tuple([String(quoted.unwrap_or_default().into()), Int(size)].into())
            }
            _ => unreachable!("checked JSON operands"),
        }
    }
}
