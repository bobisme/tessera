// Shared by the scalar interpreter and generated standalone CPU programs.
use super::json::{
    native_input::{Value, parse_bounded},
    quote,
};
use super::runtime::Scalar;
use std::sync::Arc;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_NODES: usize = 65_536;

#[derive(Clone, Copy, Debug)]
pub(crate) enum SchemaOp {
    WireVersion,
    Parse,
    Ingest,
    Print,
    SameLayout,
}

impl SchemaOp {
    pub(super) fn apply(self, input: &Scalar, mut args: impl Iterator<Item = Scalar>) -> Scalar {
        if matches!(self, Self::WireVersion) {
            let raw = text(input);
            return result(document(raw).and_then(|wire| {
                let (version, _) = envelope(&wire)?;
                Ok(Scalar::Int(version))
            }));
        }
        let arg = args.next().expect("checked schema primitive arity");
        let (version, row) = revision(input);
        if matches!(self, Self::SameLayout) {
            return Scalar::Bool(same_layout(row, revision(&arg).1));
        }
        if !valid_version(version) {
            return result(Err("invalid codec revision".into()));
        }
        result(match self {
            Self::Parse => document(text(&arg)).and_then(|wire| {
                let (actual, payload) = envelope(&wire)?;
                if actual != version {
                    return Err(format!("expected codec version {version}"));
                }
                read(row, payload, true)
            }),
            Self::Ingest => document(text(&arg)).and_then(|logical| read(row, &logical, false)),
            Self::Print => print(version, &arg),
            Self::WireVersion | Self::SameLayout => unreachable!(),
        })
    }
}

fn revision(value: &Scalar) -> (i64, &Scalar) {
    if let Scalar::Tuple(parts) = value
        && let [Scalar::Int(version), row @ Scalar::Record(_)] = parts.as_ref()
    {
        return (*version, row);
    }
    unreachable!("checked schema revision descriptor");
}

fn text(value: &Scalar) -> &str {
    let Scalar::String(text) = value else {
        unreachable!("checked schema input type");
    };
    text
}

fn result(outcome: Result<Scalar, String>) -> Scalar {
    Scalar::Result(
        outcome
            .map(Arc::new)
            .map_err(|error| Arc::new(Scalar::String(error.into()))),
    )
}

fn document(raw: &str) -> Result<Value, String> {
    if raw.len() > MAX_BYTES {
        return Err("schema input exceeds 8 MiB".into());
    }
    parse_bounded(raw, true, MAX_NODES).ok_or_else(|| "invalid or oversized schema JSON".into())
}

fn valid_version(version: i64) -> bool {
    (1..=i64::from(u32::MAX)).contains(&version)
}

fn envelope(value: &Value) -> Result<(i64, &Value), String> {
    if let Some([Value::Integer(version), payload @ Value::Array(_)]) = value.items()
        && valid_version(*version)
    {
        return Ok((*version, payload));
    }
    Err("expected [positive 32-bit version, record payload]".into())
}

fn read(row: &Scalar, input: &Value, ordered: bool) -> Result<Scalar, String> {
    use Scalar::{Bool, Int, Real, Record, String, Tuple, Unit};
    Ok(match (row, input) {
        (Int(_), Value::Integer(n)) => Int(*n),
        (Real(_), Value::Float(n)) => Real(*n),
        (Real(_), Value::Integer(n)) => Real(*n as f64),
        (Real(_), Value::Unsigned(n)) => Real(*n as f64),
        (Bool(_), Value::Bool(b)) => Bool(*b),
        (String(_), Value::String(text)) => String(text.clone()),
        (Unit, Value::Null) => Unit,
        (Record(fields), Value::Array(entries)) if ordered => {
            if fields.len() != entries.len() {
                return Err("expected one wire entry per record field".into());
            }
            Record(
                fields
                    .iter()
                    .zip(entries)
                    .map(|((name, witness), entry)| {
                        let Some([Value::String(field), value]) = entry.items() else {
                            return Err("expected [field name, value]".into());
                        };
                        if field.as_ref() != name {
                            return Err(format!("expected field '{name}' in declaration order"));
                        }
                        read_field(name, witness, value, ordered)
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        (Record(fields), Value::Object(entries)) if !ordered => {
            if fields.len() < entries.len() {
                return Err("unexpected record fields".into());
            }
            Record(
                fields
                    .iter()
                    .map(|(name, witness)| {
                        let value = entries
                            .get(name.as_str())
                            .ok_or_else(|| format!("missing field '{name}'"))?;
                        read_field(name, witness, value, ordered)
                    })
                    .collect::<Result<_, _>>()?,
            )
        }
        (Tuple(items), Value::Array(values)) if items.len() == values.len() => Tuple(
            items
                .iter()
                .zip(values)
                .enumerate()
                .map(|(index, (witness, value))| {
                    read(witness, value, ordered)
                        .map_err(|error| format!("element {index}: {error}"))
                })
                .collect::<Result<_, _>>()?,
        ),
        (Int(_), _) => return Err("expected Int".into()),
        (Real(_), _) => return Err("expected finite Real".into()),
        (Bool(_), _) => return Err("expected Bool".into()),
        (String(_), _) => return Err("expected String".into()),
        (Unit, _) => return Err("expected null".into()),
        (Tuple(items), _) => return Err(format!("expected {} tuple elements", items.len())),
        (Record(_), _) if ordered => return Err("expected ordered record entries".into()),
        (Record(_), _) => return Err("expected a JSON object".into()),
        _ => unreachable!("checked schema field type"),
    })
}

fn read_field(
    name: &str,
    witness: &Scalar,
    value: &Value,
    ordered: bool,
) -> Result<(String, Scalar), String> {
    let value =
        read(witness, value, ordered).map_err(|error| format!("field '{name}': {error}"))?;
    Ok((name.to_owned(), value))
}

fn same_layout(left: &Scalar, right: &Scalar) -> bool {
    use Scalar::*;
    match (left, right) {
        (Record(a), Record(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|((an, av), (bn, bv))| an == bn && same_layout(av, bv))
        }
        (Tuple(a), Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| same_layout(a, b))
        }
        _ => std::mem::discriminant(left) == std::mem::discriminant(right),
    }
}

fn print(version: i64, value: &Scalar) -> Result<Scalar, String> {
    let mut out = Wire(format!("[{version},"));
    out.value(value)?;
    out.push("]")?;
    Ok(Scalar::String(out.0.into()))
}

struct Wire(String);

impl Wire {
    fn push(&mut self, fragment: &str) -> Result<(), String> {
        if fragment.len() > MAX_BYTES - self.0.len() {
            return Err("schema output exceeds 8 MiB".into());
        }
        self.0.push_str(fragment);
        Ok(())
    }

    fn quoted(&mut self, text: &str) -> Result<(), String> {
        let quoted =
            quote::string(text, MAX_BYTES - self.0.len()).ok_or("schema output exceeds 8 MiB")?;
        self.push(&quoted)
    }

    fn value(&mut self, value: &Scalar) -> Result<(), String> {
        match value {
            Scalar::Int(n) => self.push(&n.to_string()),
            // Debug's shortest round-trip decimal keeps signed zero and marks
            // integral floats with a decimal point or exponent.
            Scalar::Real(n) if n.is_finite() => self.push(&format!("{n:?}")),
            Scalar::Real(_) => Err("expected finite Real".into()),
            Scalar::Bool(b) => self.push(if *b { "true" } else { "false" }),
            Scalar::Unit => self.push("null"),
            Scalar::String(text) => self.quoted(text),
            Scalar::Tuple(items) => self.array(items.iter(), Self::value),
            Scalar::Record(fields) => self.array(fields.iter(), |out, (name, value)| {
                out.push("[")?;
                out.quoted(name)?;
                out.push(",")?;
                out.value(value)?;
                out.push("]")
            }),
            _ => unreachable!("checked schema field type"),
        }
    }

    fn array<T>(
        &mut self,
        items: impl Iterator<Item = T>,
        mut write: impl FnMut(&mut Self, T) -> Result<(), String>,
    ) -> Result<(), String> {
        self.push("[")?;
        for (index, item) in items.enumerate() {
            if index != 0 {
                self.push(",")?;
            }
            write(self, item)?;
        }
        self.push("]")
    }
}
