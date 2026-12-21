use std::collections::BTreeMap;

pub(crate) type Dimensions = BTreeMap<&'static str, (usize, String)>;

pub(crate) fn extent(dims: &Dimensions, name: &str) -> Result<usize, String> {
    dims.get(name)
        .map(|&(n, _)| n)
        .ok_or_else(|| format!("cannot infer Nat '{name}' from empty input axes"))
}

pub(crate) fn observe_dims(
    mut value: Option<&native_input::Value>,
    axes: &[Option<&'static str>],
    origin: &str,
    dims: &mut Dimensions,
) -> Result<(), String> {
    for (axis, name) in axes.iter().enumerate() {
        let Some(items) = value.and_then(native_input::Value::items) else {
            break;
        };
        if let Some(name) = name {
            let here = format!("{origin} axis {axis}");
            let actual = items.len();
            let (expected, first) = dims.entry(name).or_insert_with(|| (actual, here.clone()));
            if actual != *expected {
                return Err(format!(
                    "Nat '{name}' from {first} is {expected}, but {here} has {actual}"
                ));
            }
        }
        value = items.first();
    }
    Ok(())
}
