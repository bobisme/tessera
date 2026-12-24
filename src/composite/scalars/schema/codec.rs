// The codecs of ordered-json/1 over any form of layout and value. Every limit
// and message is here, so all users of this file fail in the same order.
use super::json::{
    native_input::{Value, parse_bounded},
    quote,
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_NODES: usize = 65_536;

/// The type at one place of a record, as its codec sees it.
pub(crate) enum Shape<'a, L: Layout> {
    Int,
    Real,
    Bool,
    String,
    Unit,
    Tuple(&'a [L]),
    Record(&'a [(L::Name, L)]),
}

pub(crate) trait Layout: Sized {
    type Name: AsRef<str>;
    fn shape(&self) -> Shape<'_, Self>;
}

/// Receives a value that is read. The parts of a tuple or record come before
/// it, in order.
pub(crate) trait Sink<L: Layout> {
    fn int(&mut self, n: i64);
    fn real(&mut self, n: f64);
    fn bool(&mut self, b: bool);
    fn string(&mut self, text: &crate::shared::Arc<str>);
    fn unit(&mut self);
    fn tuple(&mut self, items: &[L]);
    fn record(&mut self, fields: &[(L::Name, L)]);
}

/// Gives the parts of a value that is printed, in order.
pub(crate) trait Source<'a, L: Layout> {
    fn int(&mut self, at: &'a L) -> i64;
    fn real(&mut self, at: &'a L) -> f64;
    fn bool(&mut self, at: &'a L) -> bool;
    fn string(&mut self, at: &'a L) -> &'a str;
}

/// The version of a document in wire form.
pub(crate) fn wire_version(raw: &str) -> Result<i64, String> {
    let wire = document(raw)?;
    Ok(envelope(&wire)?.0)
}

/// Read a document in wire form.
pub(crate) fn parse<L: Layout>(
    version: i64,
    row: &L,
    raw: &str,
    out: &mut impl Sink<L>,
) -> Result<(), String> {
    check_version(version)?;
    let wire = document(raw)?;
    let (actual, payload) = envelope(&wire)?;
    if actual != version {
        return Err(format!("expected codec version {version}"));
    }
    read(row, payload, true, out)
}

/// Read a document whose records are JSON objects.
pub(crate) fn ingest<L: Layout>(
    version: i64,
    row: &L,
    raw: &str,
    out: &mut impl Sink<L>,
) -> Result<(), String> {
    check_version(version)?;
    read(row, &document(raw)?, false, out)
}

/// Write a value in wire form.
pub(crate) fn print<'a, L: Layout>(
    version: i64,
    row: &'a L,
    from: &mut impl Source<'a, L>,
) -> Result<String, String> {
    check_version(version)?;
    let mut out = Wire(format!("[{version},"));
    out.value(row, from)?;
    out.push("]")?;
    Ok(out.0)
}

pub(crate) fn same_layout<L: Layout>(left: &L, right: &L) -> bool {
    use Shape::*;
    match (left.shape(), right.shape()) {
        (Record(a), Record(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((an, a), (bn, b))| an.as_ref() == bn.as_ref() && same_layout(a, b))
        }
        (Tuple(a), Tuple(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_layout(a, b))
        }
        (left, right) => std::mem::discriminant(&left) == std::mem::discriminant(&right),
    }
}

fn check_version(version: i64) -> Result<(), String> {
    if valid_version(version) {
        Ok(())
    } else {
        Err("invalid codec revision".into())
    }
}

fn valid_version(version: i64) -> bool {
    (1..=i64::from(u32::MAX)).contains(&version)
}

fn document(raw: &str) -> Result<Value, String> {
    if raw.len() > MAX_BYTES {
        return Err("schema input exceeds 8 MiB".into());
    }
    parse_bounded(raw, true, MAX_NODES).ok_or_else(|| "invalid or oversized schema JSON".into())
}

fn envelope(value: &Value) -> Result<(i64, &Value), String> {
    if let Some([Value::Integer(version), payload @ Value::Array(_)]) = value.items()
        && valid_version(*version)
    {
        return Ok((*version, payload));
    }
    Err("expected [positive 32-bit version, record payload]".into())
}

fn read<L: Layout>(
    row: &L,
    input: &Value,
    ordered: bool,
    out: &mut impl Sink<L>,
) -> Result<(), String> {
    use Shape::{Bool, Int, Real, Record, String, Tuple, Unit};
    match (row.shape(), input) {
        (Int, Value::Integer(n)) => out.int(*n),
        (Real, Value::Float(n)) => out.real(*n),
        (Real, Value::Integer(n)) => out.real(*n as f64),
        (Real, Value::Unsigned(n)) => out.real(*n as f64),
        (Bool, Value::Bool(b)) => out.bool(*b),
        (String, Value::String(text)) => out.string(text),
        (Unit, Value::Null) => out.unit(),
        (Record(fields), Value::Array(entries)) if ordered => {
            if fields.len() != entries.len() {
                return Err("expected one wire entry per record field".into());
            }
            for ((name, field), entry) in fields.iter().zip(entries) {
                let name = name.as_ref();
                let Some([Value::String(found), value]) = entry.items() else {
                    return Err("expected [field name, value]".into());
                };
                if **found != *name {
                    return Err(format!("expected field '{name}' in declaration order"));
                }
                read_field(name, field, value, ordered, out)?;
            }
            out.record(fields);
        }
        (Record(fields), Value::Object(entries)) if !ordered => {
            if fields.len() < entries.len() {
                return Err("unexpected record fields".into());
            }
            for (name, field) in fields {
                let name = name.as_ref();
                let value = entries
                    .get(name)
                    .ok_or_else(|| format!("missing field '{name}'"))?;
                read_field(name, field, value, ordered, out)?;
            }
            out.record(fields);
        }
        (Tuple(items), Value::Array(values)) if items.len() == values.len() => {
            for (index, (item, value)) in items.iter().zip(values).enumerate() {
                read(item, value, ordered, out)
                    .map_err(|error| format!("element {index}: {error}"))?;
            }
            out.tuple(items);
        }
        (Int, _) => return Err("expected Int".into()),
        (Real, _) => return Err("expected finite F64".into()),
        (Bool, _) => return Err("expected Bool".into()),
        (String, _) => return Err("expected String".into()),
        (Unit, _) => return Err("expected null".into()),
        (Tuple(items), _) => return Err(format!("expected {} tuple elements", items.len())),
        (Record(_), _) if ordered => return Err("expected ordered record entries".into()),
        (Record(_), _) => return Err("expected a JSON object".into()),
    }
    Ok(())
}

fn read_field<L: Layout>(
    name: &str,
    field: &L,
    value: &Value,
    ordered: bool,
    out: &mut impl Sink<L>,
) -> Result<(), String> {
    read(field, value, ordered, out).map_err(|error| format!("field '{name}': {error}"))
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

    fn value<'a, L: Layout>(
        &mut self,
        row: &'a L,
        from: &mut impl Source<'a, L>,
    ) -> Result<(), String> {
        match row.shape() {
            Shape::Int => self.push(&from.int(row).to_string()),
            Shape::Real => {
                let n = from.real(row);
                if !n.is_finite() {
                    return Err("expected finite F64".into());
                }
                // Debug's shortest round-trip decimal keeps signed zero and marks
                // integral floats with a decimal point or exponent.
                self.push(&format!("{n:?}"))
            }
            Shape::Bool => self.push(if from.bool(row) { "true" } else { "false" }),
            Shape::Unit => self.push("null"),
            Shape::String => self.quoted(from.string(row)),
            Shape::Tuple(items) => self.array(items, |out, item| out.value(item, from)),
            Shape::Record(fields) => self.array(fields, |out, (name, field)| {
                out.push("[")?;
                out.quoted(name.as_ref())?;
                out.push(",")?;
                out.value(field, from)?;
                out.push("]")
            }),
        }
    }

    fn array<'a, T>(
        &mut self,
        items: &'a [T],
        mut write: impl FnMut(&mut Self, &'a T) -> Result<(), String>,
    ) -> Result<(), String> {
        self.push("[")?;
        for (index, item) in items.iter().enumerate() {
            if index != 0 {
                self.push(",")?;
            }
            write(self, item)?;
        }
        self.push("]")
    }
}
