// Adapt the standalone argument reader to the same versioned Key decoder as
// the interpreter. Preserve unsigned seeds and signed labels exactly.
pub(crate) fn decode_key(value: &crate::json::native_input::Value) -> Option<KeyValue> {
    use crate::json::native_input::Value;
    use serde_json::Value as Json;

    fn json(value: &Value) -> Json {
        match value {
            Value::Null => Json::Null,
            Value::Bool(value) => Json::Bool(*value),
            Value::Integer(value) => Json::from(*value),
            Value::Unsigned(value) => Json::from(*value),
            Value::Float(value) => Json::from(*value),
            Value::String(value) => Json::from(value.as_ref()),
            Value::Array(items) => Json::Array(items.iter().map(json).collect()),
            Value::Object(fields) => Json::Object(
                fields
                    .iter()
                    .map(|(key, value)| (key.to_string(), json(value)))
                    .collect(),
            ),
        }
    }

    serde_json::from_value::<Key>(json(value))
        .ok()
        .map(Into::into)
}
