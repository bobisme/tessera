use super::{MAX_INPUT_BYTES, Schema, Type};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde_json::{Value, value::RawValue};
use std::{collections::BTreeMap, fmt};

impl Schema {
    /// Take explicitly supplied JSON data; no program, provider or inspector
    /// is run by the codec.
    pub fn encode_json(&self, input: &str) -> Result<Value, String> {
        check_size(input)?;
        let value = serde_json::from_str::<&RawValue>(input).map_err(|_| "invalid JSON input")?;
        Ok(Value::Array(vec![
            self.version.into(),
            self.ty.encode(value)?,
        ]))
    }

    pub fn decode_json(&self, input: &str) -> Result<Value, String> {
        check_size(input)?;
        let (version, payload): (u32, &RawValue) =
            serde_json::from_str(input).map_err(|_| "expected [version, payload]")?;
        if version != self.version {
            return Err(format!("expected codec version {}", self.version));
        }
        self.ty.decode(payload)
    }
}

fn check_size(input: &str) -> Result<(), String> {
    if input.len() > MAX_INPUT_BYTES {
        return Err("codec input exceeds 8 MiB".into());
    }
    Ok(())
}

impl Type {
    fn encode(&self, raw: &RawValue) -> Result<Value, String> {
        match self {
            Self::Record { fields } => {
                let mut values = serde_json::from_str::<Record<'_>>(raw.get())
                    .map_err(|_| "expected a JSON object with unique field names")?
                    .0;
                let mut ordered = Vec::with_capacity(fields.len());
                for field in fields {
                    let raw = values
                        .remove(&field.name)
                        .ok_or_else(|| format!("missing field '{}'", field.name))?;
                    ordered.push(Value::Array(vec![
                        Value::String(field.name.clone()),
                        field
                            .ty
                            .encode(raw)
                            .map_err(|e| format!("field '{}': {e}", field.name))?,
                    ]));
                }
                if !values.is_empty() {
                    return Err("unexpected record fields".into());
                }
                Ok(Value::Array(ordered))
            }
            Self::Tuple { elements } => tuple(elements, raw, Self::encode),
            _ => self.scalar(raw),
        }
    }

    fn decode(&self, raw: &RawValue) -> Result<Value, String> {
        match self {
            Self::Record { fields } => {
                let values: Vec<(&RawValue, &RawValue)> = serde_json::from_str(raw.get())
                    .map_err(|_| "expected an array of [field name, value] entries")?;
                if fields.len() != values.len() {
                    return Err("expected one wire entry per record field".into());
                }
                let mut record = serde_json::Map::new();
                for (field, (name, value)) in fields.iter().zip(values) {
                    if !serde_json::from_str::<String>(name.get()).is_ok_and(|n| n == field.name) {
                        return Err(format!(
                            "expected field '{}' in declaration order",
                            field.name
                        ));
                    }
                    let decoded = field
                        .ty
                        .decode(value)
                        .map_err(|e| format!("field '{}': {e}", field.name))?;
                    record.insert(field.name.clone(), decoded);
                }
                Ok(Value::Object(record))
            }
            Self::Tuple { elements } => tuple(elements, raw, Self::decode),
            _ => self.scalar(raw),
        }
    }

    fn scalar(&self, raw: &RawValue) -> Result<Value, String> {
        let text = raw.get();
        let value = match self {
            Self::Unit if text == "null" => Some(Value::Null),
            Self::Int | Self::I64 => serde_json::from_str::<i64>(text).ok().map(Value::from),
            Self::U8 => serde_json::from_str::<u8>(text).ok().map(Value::from),
            Self::Bool => serde_json::from_str::<bool>(text).ok().map(Value::Bool),
            Self::String => serde_json::from_str::<String>(text).ok().map(Value::String),
            // RawValue already validated JSON syntax. Parse directly as f64
            // so the shortest round-trip decimal recovers the same value.
            Self::Real => text
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number),
            _ => None,
        };
        value.ok_or_else(|| format!("expected {}", self.layout()))
    }
}

fn tuple(
    elements: &[Type],
    raw: &RawValue,
    convert: impl Fn(&Type, &RawValue) -> Result<Value, String>,
) -> Result<Value, String> {
    let values: Vec<&RawValue> =
        serde_json::from_str(raw.get()).map_err(|_| "expected a JSON array for a tuple")?;
    if elements.len() != values.len() {
        return Err(format!("expected {} tuple elements", elements.len()));
    }
    elements
        .iter()
        .zip(values)
        .enumerate()
        .map(|(index, (ty, value))| convert(ty, value).map_err(|e| format!("element {index}: {e}")))
        .collect::<Result<_, _>>()
        .map(Value::Array)
}

struct Record<'a>(BTreeMap<String, &'a RawValue>);

impl<'de> serde::Deserialize<'de> for Record<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UniqueFields;

        impl<'de> Visitor<'de> for UniqueFields {
            type Value = Record<'de>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a JSON object with unique field names")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut entries: M) -> Result<Self::Value, M::Error> {
                let mut fields = BTreeMap::new();
                while let Some((name, value)) = entries.next_entry()? {
                    if fields.insert(name, value).is_some() {
                        return Err(de::Error::custom("duplicate field name"));
                    }
                }
                Ok(Record(fields))
            }
        }

        deserializer.deserialize_map(UniqueFields)
    }
}
