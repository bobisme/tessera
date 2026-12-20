fn extent(axis: &str, dims: &Bindings) -> Option<usize> {
    axis.parse().ok().or_else(|| dims.get(axis).copied())
}

fn bind_dense_axes(
    name: &str,
    index: usize,
    declared: &[&str],
    actual: impl ExactSizeIterator<Item = Option<usize>>,
    dims: &mut Bindings,
) -> Result<(), String> {
    let error = |why: &str| format!("array crossing to {name}: argument {} {why}", index + 1);
    if actual.len() != declared.len() {
        return Err(error(&format!(
            "expects rank {}, got {}",
            declared.len(),
            actual.len()
        )));
    }
    for (axis, (symbol, actual)) in declared.iter().zip(actual).enumerate() {
        if let Some(actual) = actual {
            if let Some(expected) = extent(symbol, dims) {
                if actual != expected {
                    return Err(error(&format!(
                        "axis {axis} expects {symbol}={expected}, got {actual}"
                    )));
                }
            } else {
                dims.insert((*symbol).into(), actual);
            }
        }
    }
    Ok(())
}
