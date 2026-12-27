// Standalone launcher JSON arguments use the same token lexer as std.json.
use crate::shared::Arc;
use std::collections::BTreeMap;

pub(crate) enum Value {
    Null,
    Bool(bool),
    Integer(i64),
    Unsigned(u64),
    Float(f64),
    String(Arc<str>),
    Array(Vec<Value>),
    Object(BTreeMap<Arc<str>, Value>),
}

impl Value {
    /// Whether this is a whole number that needs more than 64 bits. Most of them
    /// were read as the nearest F64, so they must not become an Int.
    fn beyond_word(&self) -> bool {
        match self {
            Self::Unsigned(_) => true,
            Self::Float(x) => x.fract() == 0.0 && x.abs() >= 9_223_372_036_854_775_808.0,
            _ => false,
        }
    }

    pub(crate) fn items(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub(crate) fn field(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => fields.get(name),
            _ => None,
        }
    }
}

struct Reader<'a> {
    raw: &'a [u8],
    at: usize,
    unique_fields: bool,
    remaining_nodes: usize,
    token_detail: Option<(usize, &'static str)>,
}

impl<'a> Reader<'a> {
    fn new(raw: &'a str, unique_fields: bool, nodes: usize) -> Self {
        Self {
            raw: raw.as_bytes(),
            at: 0,
            unique_fields,
            remaining_nodes: nodes,
            token_detail: None,
        }
    }

    fn document(&mut self) -> Option<Value> {
        let value = self.value(0)?;
        self.peek().is_none().then_some(value)
    }

    fn peek(&mut self) -> Option<u8> {
        while self
            .raw
            .get(self.at)
            .is_some_and(|&b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.at += 1;
        }
        self.raw.get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() != Some(byte) {
            return false;
        }
        self.at += 1;
        true
    }

    fn token(&mut self) -> Option<Arc<str>> {
        let limits = super::Limits {
            bytes: self.raw.len(),
            token_bytes: self.raw.len(),
        };
        let (next, spelling) = match super::decode::token(self.raw, self.at, limits, false) {
            Ok(token) => token,
            Err(error) => {
                self.token_detail = error.detail;
                return None;
            }
        };
        self.at = next;
        Some(spelling.into())
    }

    fn list<T>(
        &mut self,
        close: u8,
        mut element: impl FnMut(&mut Self) -> Option<T>,
    ) -> Option<Vec<T>> {
        let mut items = Vec::new();
        if !self.eat(close) {
            loop {
                items.push(element(self)?);
                if self.eat(close) {
                    break;
                }
                if !self.eat(b',') {
                    return None;
                }
            }
        }
        Some(items)
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        self.remaining_nodes = self.remaining_nodes.checked_sub(1)?;
        let first = self.peek()?;
        match first {
            b'[' | b'{' if depth >= 127 => None,
            b'[' => {
                self.at += 1;
                self.list(b']', |p| p.value(depth + 1)).map(Value::Array)
            }
            b'{' => {
                self.at += 1;
                let fields = self.list(b'}', |p| {
                    if p.peek()? != b'"' {
                        return None;
                    }
                    let name = p.token()?;
                    if !p.eat(b':') {
                        return None;
                    }
                    Some((name, p.value(depth + 1)?))
                })?;
                let count = fields.len();
                let fields: BTreeMap<_, _> = fields.into_iter().collect();
                if self.unique_fields && fields.len() != count {
                    return None;
                }
                Some(Value::Object(fields))
            }
            _ => {
                let token = self.token()?;
                Some(match first {
                    b'"' => Value::String(token),
                    b'n' => Value::Null,
                    b't' => Value::Bool(true),
                    b'f' => Value::Bool(false),
                    _ if token.as_ref() == "-0" => Value::Float(-0.0),
                    _ => {
                        if let Ok(n) = token.parse::<i64>() {
                            Value::Integer(n)
                        } else if let Ok(n) = token.parse::<u64>() {
                            Value::Unsigned(n)
                        } else {
                            let n = token.parse::<f64>().ok().filter(|n| n.is_finite())?;
                            Value::Float(n)
                        }
                    }
                })
            }
        }
    }
}

pub(crate) fn parse(raw: &str, unique_fields: bool) -> Option<Value> {
    parse_bounded(raw, unique_fields, usize::MAX)
}

pub(crate) fn parse_bounded(raw: &str, unique_fields: bool, nodes: usize) -> Option<Value> {
    Reader::new(raw, unique_fields, nodes).document()
}

// Scalar input decoding is also selected for older non-symbolic launchers.
macro_rules! typed_arguments {
    () => {
        mod typed {
            use super::super::super::runtime::{Kind, Scalar, dense_volume, input, pack};
            use super::super::super::table_storage::{Key, Table};
            use super::{Reader, Value};
            use crate::shared::Arc;

            pub(crate) struct ArgumentError {
                pub(crate) message: String,
                pub(crate) detail: Option<String>,
            }

            impl From<String> for ArgumentError {
                fn from(message: String) -> Self {
                    Self {
                        message,
                        detail: None,
                    }
                }
            }

            pub(crate) fn parse_arguments(
                raw: &str,
                count: usize,
            ) -> Result<Vec<Value>, ArgumentError> {
                let mut reader = Reader::new(raw, false, usize::MAX);
                let values = match reader.document() {
                    Some(Value::Array(values)) => values,
                    _ => {
                        let message = "expected a JSON argument array".to_owned();
                        let detail = reader.token_detail.map(|(consumed, reason)| {
                            // JSON diagnostics count bytes (not characters), and
                            // a consumed newline leaves the next column at zero.
                            let mut lines =
                                raw.as_bytes()[..consumed].rsplit(|&byte| byte == b'\n');
                            let column = lines.next().unwrap().len();
                            let line = 1 + lines.count();
                            format!("{message}: {reason} at line {line} column {column}")
                        });
                        return Err(ArgumentError { message, detail });
                    }
                };
                if values.len() != count {
                    return Err(
                        format!("expected {count} scalar arguments, got {}", values.len()).into(),
                    );
                }
                Ok(values)
            }

            pub(crate) fn arguments(
                raw: &str,
                kinds: &[Kind],
            ) -> Result<Vec<Scalar>, ArgumentError> {
                decode_arguments(&parse_arguments(raw, kinds.len())?, kinds).map_err(Into::into)
            }

            pub(crate) fn decode_arguments(
                values: &[Value],
                kinds: &[Kind],
            ) -> Result<Vec<Scalar>, String> {
                kinds
                    .iter()
                    .zip(values)
                    .enumerate()
                    .map(|(i, (kind, value))| {
                        scalar(kind, value).map_err(|e| format!("argument {}: {e}", i + 1))
                    })
                    .collect()
            }

            fn scalar(kind: &Kind, value: &Value) -> Result<Scalar, String> {
                let expected = || format!("expected {kind}");
                let primitive = |word: String| input(kind.clone(), &word).map_err(|_| expected());
                match (kind, value) {
                    (Kind::RandomKey, value) => crate::random::decode_key(value)
                        .map(Scalar::RandomKey)
                        .ok_or_else(expected),
                    (Kind::String, Value::String(text)) => Ok(Scalar::String(text.clone().into())),
                    (Kind::Rune, Value::String(text)) => {
                        let mut runes = text.chars();
                        let rune = runes.next().ok_or_else(expected)?;
                        if runes.next().is_some() {
                            return Err(expected());
                        }
                        Ok(Scalar::Rune(rune))
                    }
                    (Kind::Bytes, Value::Array(items)) => {
                        let bytes = items
                            .iter()
                            .map(|item| match item {
                                Value::Integer(n) => u8::try_from(*n).ok(),
                                _ => None,
                            })
                            .collect::<Option<_>>()
                            .ok_or_else(expected)?;
                        Ok(Scalar::Bytes(bytes))
                    }
                    (Kind::Seq(element), Value::Array(items)) => {
                        sequence(element, items).map(|items| Scalar::Seq(items.into()))
                    }
                    (Kind::Dense(element, shape), value) => dense(element, shape, value),
                    (Kind::Tuple(kinds), Value::Array(items)) if kinds.len() == items.len() => {
                        kinds
                            .iter()
                            .zip(items)
                            .enumerate()
                            .map(|(i, (kind, item))| {
                                scalar(kind, item).map_err(|e| format!("member {}: {e}", i + 1))
                            })
                            .collect::<Result<_, _>>()
                            .map(Scalar::Tuple)
                    }
                    (Kind::Record(kinds), Value::Object(fields)) if kinds.len() == fields.len() => {
                        kinds
                            .iter()
                            .map(|(name, kind)| {
                                let item = fields.get(name.as_str()).ok_or_else(expected)?;
                                scalar(kind, item)
                                    .map(|value| (name.as_str().into(), value))
                                    .map_err(|e| format!("field {name}: {e}"))
                            })
                            .collect::<Result<_, _>>()
                            .map(Scalar::Record)
                    }
                    (Kind::Option(_), Value::Null) => Ok(Scalar::Option(None)),
                    (Kind::Option(element), Value::Object(fields)) if fields.len() == 1 => {
                        let item = fields.get("some").ok_or_else(expected)?;
                        scalar(element, item).map(|item| Scalar::Option(Some(item.into())))
                    }
                    (Kind::Result(ok, err), Value::Object(fields)) if fields.len() == 1 => {
                        let (tag, item) = fields.first_key_value().unwrap();
                        match tag.as_ref() {
                            "ok" => scalar(ok, item).map(Scalar::ok),
                            "err" => scalar(err, item).map(|item| Scalar::Result(Err(item.into()))),
                            _ => Err(expected()),
                        }
                    }
                    (Kind::Map(key, item), value) => map(key, item, value),
                    (Kind::Set(key), Value::Array(items)) => {
                        let mut set = Table::default();
                        for item in sequence(key, items)?.iter() {
                            set.get_or_insert(Key::try_from(item)?, ());
                        }
                        Ok(Scalar::Set(set.into()))
                    }
                    (
                        Kind::Nominal(_)
                        | Kind::Applied(..)
                        | Kind::ErrorSet(_)
                        | Kind::Transition(..)
                        | Kind::Utf8Error,
                        _,
                    ) => Err(format!(
                        "{kind} must be constructed inside a Tessera program"
                    )),
                    (Kind::Unit, Value::Null) => Ok(Scalar::Unit),
                    (Kind::Bool, Value::Bool(b)) => Ok(Scalar::Bool(*b)),
                    (
                        Kind::Int(_) | Kind::I64 | Kind::U8 | Kind::Real | Kind::F32,
                        Value::Integer(n),
                    ) => primitive(n.to_string()),
                    (Kind::Int(None) | Kind::I64, value) if value.beyond_word() => {
                        Err("expected a whole number of at most 64 bits".into())
                    }
                    (Kind::Real | Kind::F32, Value::Unsigned(n)) => primitive(n.to_string()),
                    (Kind::Real | Kind::F32, Value::Float(n)) => primitive(n.to_string()),
                    (Kind::Set(key), _) => Err(format!("expected {}", Kind::Seq(key.clone()))),
                    _ => Err(expected()),
                }
            }

            fn sequence(kind: &Kind, items: &[Value]) -> Result<Arc<[Scalar]>, String> {
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        scalar(kind, item).map_err(|e| format!("element {}: {e}", i + 1))
                    })
                    .collect()
            }

            fn dense(
                element: &Kind,
                shape: &[Option<usize>],
                value: &Value,
            ) -> Result<Scalar, String> {
                let Value::Array(items) = value else {
                    return Err("expected a JSON array for a dense axis".into());
                };
                if let Some(expected) = shape[0]
                    && items.len() != expected
                {
                    return Err(format!(
                        "array extent {} does not match expected {expected}",
                        items.len()
                    ));
                }
                let items = items
                    .iter()
                    .map(|item| match &shape[1..] {
                        [] => scalar(element, item),
                        tail => dense(element, tail, item),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                pack(&items, shape, false, dense_volume)
            }

            fn map(key: &Kind, item: &Kind, value: &Value) -> Result<Scalar, String> {
                let Value::Array(entries) = value else {
                    return Err("expected a JSON array of map entries".into());
                };
                let mut table = Table::default();
                for (i, entry) in entries.iter().enumerate() {
                    let Value::Array(pair) = entry else {
                        return Err(format!("map entry {} must be a [key, value] pair", i + 1));
                    };
                    let [k, v] = pair.as_slice() else {
                        return Err(format!("map entry {} must be a [key, value] pair", i + 1));
                    };
                    let k = scalar(key, k).map_err(|e| format!("map entry {} key: {e}", i + 1))?;
                    let v =
                        scalar(item, v).map_err(|e| format!("map entry {} value: {e}", i + 1))?;
                    table.insert(Key::try_from(&k)?, v);
                }
                Ok(Scalar::Map(table.into()))
            }
        }

        pub(crate) use typed::{ArgumentError, arguments, decode_arguments, parse_arguments};
    };
}
